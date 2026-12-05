mod common;

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use common::{Answer, Server, Silent, key};
use ottertrail::{Error, Event, Options, RESERVED_EVENT_NAMES, TrackResult, Value, track};

const ID: &str = "9b2c1f5e-8d4a-4c3b-a1e2-7f6d5c4b3a29";

fn options(origin: &str) -> Options {
    Options::new().host(origin).secret_key(key())
}

fn event() -> Event {
    Event::new("subscription_started", "42")
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

/// The values of a string field in a body, in order, such as every event's `"id"`.
fn strings(body: &str, name: &str) -> Vec<String> {
    let start = format!(r#""{name}":""#);
    body.match_indices(&start)
        .map(|(at, _)| {
            let rest = &body[at + start.len()..];
            rest[..rest.find('"').unwrap()].to_owned()
        })
        .collect()
}

fn numbers(body: &str, name: &str) -> Vec<u64> {
    let start = format!(r#""{name}":"#);
    body.match_indices(&start)
        .map(|(at, _)| {
            let rest = &body[at + start.len()..];
            let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap();
            rest[..end].parse().unwrap()
        })
        .collect()
}

fn is_uuid_v4(id: &str) -> bool {
    let bytes = id.as_bytes();
    id.len() == 36
        && id.chars().enumerate().all(|(index, c)| match index {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_digit() || ('a'..='f').contains(&c),
        })
        && bytes[14] == b'4'
        && matches!(bytes[19], b'8' | b'9' | b'a' | b'b')
}

mod request {
    use super::*;

    #[test]
    fn sends_the_batch_as_the_instance_reads_it() {
        let server = Server::start(vec![Answer::json(
            202,
            r#"{"stored":1,"tooOld":1,"ignored":0}"#,
        )]);
        let events = [
            Event::new("subscription_started", "  42 ")
                .id(ID)
                .occurred_at_millis(1_796_457_690_086)
                .path("/checkout?plan=team#top")
                .property("plan", "team")
                .property("seats", 5)
                .property("price", 9.5)
                .property("small", 0.1_f32)
                .property("big", u64::MAX)
                .property("yearly", false)
                .property("coupon", Value::NULL)
                .property("referrer", None::<&str>)
                .property("note", "a \"quote\"\n\u{1}é🦦")
                .property("plan", "business"),
            Event::new("invoice_paid", 7)
                .id("9B2C1F5E-8D4A-4C3B-A1E2-7F6D5C4B3A2A")
                .occurred_at(UNIX_EPOCH + Duration::from_millis(1_796_457_000_000)),
        ];
        let result = track(
            &events,
            &options(&format!("{}/", server.origin))
                .environment("staging")
                .release("api@2.3.0"),
        )
        .unwrap();
        assert_eq!((result.stored, result.too_old, result.ignored), (1, 1, 0));

        let requests = server.finish();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        assert_eq!(request.method, "POST");
        assert_eq!(request.target, "/api/server-events");
        assert_eq!(request.headers["content-type"], "application/json");
        assert_eq!(
            request.headers["authorization"],
            format!("Bearer {}", key())
        );
        assert_eq!(
            request.body,
            concat!(
                r#"{"v":1,"environment":"staging","release":"api@2.3.0","events":["#,
                r#"{"id":"9b2c1f5e-8d4a-4c3b-a1e2-7f6d5c4b3a29","name":"subscription_started","#,
                r#""occurredAt":1796457690086,"userId":"42","path":"/checkout?plan=team#top","#,
                r#""properties":{"plan":"business","seats":5,"price":9.5,"small":0.1,"#,
                r#""big":18446744073709551615,"yearly":false,"coupon":null,"referrer":null,"#,
                r#""note":"a \"quote\"\n\u0001é🦦"}},"#,
                r#"{"id":"9B2C1F5E-8D4A-4C3B-A1E2-7F6D5C4B3A2A","name":"invoice_paid","#,
                r#""occurredAt":1796457000000,"userId":"7"}]}"#,
            )
        );
    }

    #[test]
    fn production_and_no_release_send_nothing() {
        let server = Server::start(vec![Answer::stored(1)]);
        track(
            &[event().id(ID).occurred_at_millis(1)],
            &options(&server.origin),
        )
        .unwrap();
        assert_eq!(
            server.finish()[0].body,
            concat!(
                r#"{"v":1,"events":[{"id":"9b2c1f5e-8d4a-4c3b-a1e2-7f6d5c4b3a29","#,
                r#""name":"subscription_started","occurredAt":1,"userId":"42"}]}"#,
            )
        );
    }

    #[test]
    fn the_secret_key_is_only_in_the_authorization_header() {
        let server = Server::start(vec![Answer::stored(1)]);
        track(&[event()], &options(&server.origin)).unwrap();
        let request = &server.finish()[0];
        let hex = &key()[3..];
        assert!(!request.body.contains(hex));
        let others = request
            .head
            .lines()
            .filter(|line| !line.to_ascii_lowercase().starts_with("authorization:"));
        for line in others {
            assert!(!line.contains(hex), "{line}");
        }
    }

    #[test]
    fn makes_an_id_and_a_time_for_each_event() {
        let server = Server::start(vec![Answer::stored(3)]);
        let before = now_millis();
        track(
            &[event(), event(), event().id(ID)],
            &options(&server.origin),
        )
        .unwrap();
        let after = now_millis();
        let body = &server.finish()[0].body;

        let ids = strings(body, "id");
        assert_eq!(ids.len(), 3);
        assert!(is_uuid_v4(&ids[0]) && is_uuid_v4(&ids[1]), "{ids:?}");
        assert_ne!(ids[0], ids[1]);
        assert_eq!(ids[2], ID);

        let times = numbers(body, "occurredAt");
        assert_eq!(times.len(), 3);
        for time in times {
            assert!((before..=after).contains(&time), "{time}");
        }
    }

    #[test]
    fn a_new_call_makes_new_ids() {
        let server = Server::start(vec![Answer::stored(1), Answer::stored(1)]);
        let events = [event()];
        track(&events, &options(&server.origin)).unwrap();
        track(&events, &options(&server.origin)).unwrap();
        let requests = server.finish();
        assert_ne!(
            strings(&requests[0].body, "id"),
            strings(&requests[1].body, "id")
        );
    }

    #[test]
    fn takes_50_events() {
        let server = Server::start(vec![Answer::stored(50)]);
        let events = vec![event(); 50];
        assert_eq!(track(&events, &options(&server.origin)).unwrap().stored, 50);
        assert_eq!(strings(&server.finish()[0].body, "id").len(), 50);
    }

    #[test]
    fn takes_every_limit_at_its_edge() {
        let server = Server::start(vec![Answer::stored(1)]);
        let mut event = Event::new("e".repeat(200), "u".repeat(200))
            .path(format!("/{}", "p".repeat(2047)))
            .occurred_at_millis(8_640_000_000_000_000);
        for index in 0..29 {
            event = event.property(format!("{index:0>100}"), "v".repeat(100));
        }
        event = event.property("last", "x".repeat(500));
        track(
            &[event],
            &options(&server.origin)
                .environment(format!("a{}", "-".repeat(63)))
                .release("r".repeat(200)),
        )
        .unwrap();
        server.finish();
    }
}

/// Checks that an argument is refused with `error`, and that nothing is sent.
fn refused(events: &[Event], options: Options, error: Error) {
    let silent = Silent::start();
    let options = options.host(&silent.origin).secret_key(key());
    assert_eq!(track(events, &options), Err(error.clone()), "{events:?}");
    silent.assert_nothing_came();
    assert!(error.to_string().starts_with("Ottertrail: "));
}

fn refused_event(event: Event, error: Error) {
    refused(&[event], Options::new(), error);
}

mod checks {
    use super::*;

    #[test]
    fn the_number_of_events() {
        refused(&[], Options::new(), Error::EventCount);
        refused(&vec![event(); 51], Options::new(), Error::EventCount);
    }

    #[test]
    fn names() {
        for name in [
            String::new(),
            "e".repeat(201),
            "a\nb".to_owned(),
            "tab\there".to_owned(),
            "nul\0".to_owned(),
            "\u{7F}".to_owned(),
        ] {
            refused_event(Event::new(name, "42"), Error::EventName);
        }
        // 200 code points, as the instance counts them, though 400 UTF-16 code units.
        let server = Server::start(vec![Answer::stored(1)]);
        track(
            &[Event::new("🦦".repeat(200), "42")],
            &options(&server.origin),
        )
        .unwrap();
        server.finish();
    }

    #[test]
    fn the_trackers_names() {
        assert_eq!(
            RESERVED_EVENT_NAMES,
            [
                "pageview",
                "engagement",
                "experiment",
                "error",
                "outbound_link",
                "file_download",
                "not_found",
                "vitals"
            ]
        );
        for name in RESERVED_EVENT_NAMES {
            refused_event(Event::new(name, "42"), Error::ReservedEventName);
        }
        // Only the exact names.
        let server = Server::start(vec![Answer::stored(2)]);
        track(
            &[
                Event::new("Pageview", "42"),
                Event::new("pageview_shown", "42"),
            ],
            &options(&server.origin),
        )
        .unwrap();
        server.finish();
    }

    #[test]
    fn user_ids_as_sign_user_id_checks_them() {
        for user_id in ["", "   ", "\u{FEFF}\t"] {
            refused_event(Event::new("e", user_id), Error::UserIdLength);
        }
        refused_event(Event::new("e", "u".repeat(201)), Error::UserIdLength);
        // An emoji counts as 2, as JavaScript counts it.
        refused_event(Event::new("e", "🦦".repeat(101)), Error::UserIdLength);
        refused_event(Event::new("e", "a\nb"), Error::UserIdControlCharacter);
        refused_event(Event::new("e", "a\u{85}b"), Error::UserIdControlCharacter);
    }

    #[test]
    fn integer_user_ids_are_sent_as_text() {
        let server = Server::start(vec![Answer::stored(3)]);
        track(
            &[
                Event::new("e", 42),
                Event::new("e", -7_i64),
                Event::new("e", u64::MAX),
            ],
            &options(&server.origin),
        )
        .unwrap();
        assert_eq!(
            strings(&server.finish()[0].body, "userId"),
            ["42", "-7", "18446744073709551615"]
        );
    }

    #[test]
    fn ids() {
        for id in [
            "",
            "not-a-uuid",
            "9b2c1f5e8d4a4c3ba1e27f6d5c4b3a29",
            "9b2c1f5e-8d4a-4c3b-a1e2-7f6d5c4b3a2",
            "9b2c1f5e-8d4a-4c3b-a1e2-7f6d5c4b3a29a",
            "9b2c1f5e-8d4a-4c3b-a1e2-7f6d5c4b3a2g",
            "{9b2c1f5e-8d4a-4c3b-a1e2-7f6d5c4b3a2}",
            " 9b2c1f5e-8d4a-4c3b-a1e2-7f6d5c4b3a2",
        ] {
            refused_event(event().id(id), Error::EventId);
        }
    }

    #[test]
    fn times() {
        refused_event(
            event().occurred_at(UNIX_EPOCH - Duration::from_millis(1)),
            Error::OccurredAt,
        );
        refused_event(
            event().occurred_at_millis(8_640_000_000_000_001),
            Error::OccurredAt,
        );
        refused_event(
            event().occurred_at(UNIX_EPOCH + Duration::from_millis(8_640_000_000_000_001)),
            Error::OccurredAt,
        );
    }

    #[test]
    fn paths() {
        for path in [
            String::new(),
            "checkout".to_owned(),
            "//example.com/checkout".to_owned(),
            "https://example.com/checkout".to_owned(),
            format!("/{}", "p".repeat(2048)),
            // 2,049 UTF-16 code units.
            format!("/{}🦦", "p".repeat(2046)),
        ] {
            refused_event(event().path(path), Error::Path);
        }
    }

    #[test]
    fn properties() {
        let mut many = event();
        for index in 0..31 {
            many = many.property(index.to_string(), index);
        }
        refused_event(many, Error::TooManyProperties);

        for name in [String::new(), "n".repeat(101), "a\0b".to_owned()] {
            refused_event(event().property(name, 1), Error::PropertyName);
        }
        for value in [
            Value::from("v".repeat(501)),
            Value::from("🦦".repeat(251)),
            Value::from("a\0b"),
            Value::from(f64::NAN),
            Value::from(f64::INFINITY),
            Value::from(f32::NEG_INFINITY),
        ] {
            refused_event(event().property("p", value), Error::PropertyValue);
        }

        // 17 texts of 500 bytes are more than 8,192 bytes as JSON.
        let mut large = event();
        for index in 0..17 {
            large = large.property(index.to_string(), "v".repeat(500));
        }
        refused_event(large, Error::PropertiesSize);

        // Escapes count as JSON.stringify() writes them: 6 bytes for \u0001. Unescaped, these
        // would be 1,500 bytes.
        let escaped = event()
            .property("a", "\u{1}".repeat(500))
            .property("b", "\u{1}".repeat(500))
            .property("c", "\u{1}".repeat(500));
        refused_event(escaped, Error::PropertiesSize);
    }

    /// Properties of 7,701 bytes and the last text, as JSON.stringify() writes them. It writes 1e20
    /// as 100000000000000000000, 21 bytes, and the instance measures that. serde_json sends 1e+20.
    fn sized(last: usize) -> Event {
        let mut event = event().property("f00", 1e20).property("f01", 1e20);
        for index in 0..15 {
            event = event.property(format!("t{index:02}"), "v".repeat(500));
        }
        event.property("t15", "v".repeat(last))
    }

    #[test]
    fn measures_the_size_as_the_instance_does() {
        // 8,193 bytes as the instance measures them, though 8,163 as sent.
        refused_event(sized(492), Error::PropertiesSize);
        let server = Server::start(vec![Answer::stored(1)]);
        track(&[sized(491)], &options(&server.origin)).unwrap();
        let body = &server.finish()[0].body;
        assert!(body.contains(r#""f00":1e+20,"#), "{body}");
    }

    #[test]
    fn a_property_set_again_counts_once() {
        let mut event = event();
        for index in 0..31 {
            event = event.property(format!("p{}", index % 30), index);
        }
        let server = Server::start(vec![Answer::stored(1)]);
        track(&[event], &options(&server.origin)).unwrap();
        assert!(server.finish()[0].body.contains(r#""p0":30,"#));
    }

    #[test]
    fn environments() {
        for environment in [
            String::new(),
            "-staging".to_owned(),
            ".staging".to_owned(),
            "stag ing".to_owned(),
            "staging/eu".to_owned(),
            "stagé".to_owned(),
            format!("a{}", "b".repeat(64)),
        ] {
            refused(
                &[event()],
                Options::new().environment(environment),
                Error::Environment,
            );
        }
    }

    #[test]
    fn releases() {
        for release in [
            String::new(),
            "r".repeat(201),
            "api 2.3.0".to_owned(),
            "api\u{3000}2".to_owned(),
            "api\u{FEFF}2".to_owned(),
            "api\u{7F}".to_owned(),
        ] {
            refused(&[event()], Options::new().release(release), Error::Release);
        }
    }

    #[test]
    fn the_timeout() {
        refused(
            &[event()],
            Options::new().timeout(Duration::ZERO),
            Error::ZeroTimeout,
        );
    }

    #[test]
    fn hosts() {
        for host in [
            "name.ottertrail.app",
            "http://name.ottertrail.app",
            "https://name.ottertrail.app/api",
            "https://name.ottertrail.app?x",
            "https://user@name.ottertrail.app",
        ] {
            let options = Options::new().host(host).secret_key(key());
            assert_eq!(
                track(&[event()], &options),
                Err(Error::InvalidHost),
                "{host}"
            );
        }
        let options = Options::new().host("").secret_key(key());
        assert_eq!(track(&[event()], &options), Err(Error::MissingHost));
    }

    #[test]
    fn secret_keys_and_never_shows_them() {
        let silent = Silent::start();
        let empty = Options::new().host(&silent.origin).secret_key("");
        assert_eq!(track(&[event()], &empty), Err(Error::MissingSecretKey));
        let invalid = format!("sk_{}", "0123456789ABCDEF".repeat(4));
        let options = Options::new().host(&silent.origin).secret_key(&invalid);
        let error = track(&[event()], &options).unwrap_err();
        assert_eq!(error, Error::InvalidSecretKey);
        for text in [
            error.to_string(),
            format!("{error:?}"),
            format!("{options:?}"),
        ] {
            assert!(!text.contains(&invalid[3..]), "{text}");
        }
        silent.assert_nothing_came();
    }

    #[test]
    fn events_are_checked_before_the_options() {
        let options = Options::new().host("").secret_key("");
        assert_eq!(track(&[], &options), Err(Error::EventCount));
        assert_eq!(
            track(&[Event::new("pageview", "42")], &options),
            Err(Error::ReservedEventName)
        );
        assert_eq!(
            track(&[event()], &options.clone().environment("-")),
            Err(Error::Environment)
        );
        assert_eq!(track(&[event()], &options), Err(Error::MissingHost));
    }
}

mod retries {
    use super::*;

    #[test]
    fn sends_the_same_body_again_after_429_and_503() {
        let server = Server::start(vec![
            Answer::retry(503, "unavailable", "0"),
            Answer::retry(429, "too_many", "0"),
            Answer::stored(2),
        ]);
        let result = track(&[event(), event()], &options(&server.origin)).unwrap();
        assert_eq!(result.stored, 2);
        let requests = server.finish();
        assert_eq!(requests.len(), 3);
        assert_eq!(strings(&requests[0].body, "id").len(), 2);
        for request in &requests[1..] {
            assert_eq!(request.body, requests[0].body);
            assert_eq!(
                request.headers["authorization"],
                format!("Bearer {}", key())
            );
        }
    }

    #[test]
    fn waits_as_long_as_retry_after_says() {
        // Without it, the first wait is 1 second.
        let server = Server::start(vec![Answer::retry(429, "too_many", "2"), Answer::stored(1)]);
        let start = Instant::now();
        track(&[event()], &options(&server.origin)).unwrap();
        let waited = start.elapsed();
        assert!(waited >= Duration::from_secs(2), "{waited:?}");
        server.finish();
    }

    #[test]
    fn waits_1_then_2_seconds_without_retry_after() {
        let server = Server::start(vec![
            Answer::json(
                503,
                r#"{"error":"unavailable","message":"Send them again."}"#,
            ),
            Answer::json(
                503,
                r#"{"error":"unavailable","message":"Send them again."}"#,
            ),
            Answer::stored(1),
        ]);
        let start = Instant::now();
        track(&[event()], &options(&server.origin)).unwrap();
        let waited = start.elapsed();
        assert!(waited >= Duration::from_secs(3), "{waited:?}");
        assert!(waited < Duration::from_secs(10), "{waited:?}");
        assert_eq!(server.finish().len(), 3);
    }

    #[test]
    fn gives_up_after_3_attempts_with_the_last_answer() {
        let server = Server::start(vec![
            Answer::retry(503, "unavailable", "0"),
            Answer::retry(503, "unavailable", "0"),
            Answer::Http(
                429,
                vec![("Retry-After", "0".to_owned())],
                r#"{"error":"too_many","message":"Too many events."}"#.to_owned(),
            ),
        ]);
        let error = track(&[event()], &options(&server.origin)).unwrap_err();
        assert_eq!(
            error,
            Error::Http {
                status: 429,
                code: Some("too_many".to_owned()),
                message: Some("Too many events.".to_owned()),
            }
        );
        assert_eq!(server.finish().len(), 3);
    }

    #[test]
    fn sends_again_after_a_lost_connection() {
        let server = Server::start(vec![Answer::Close, Answer::stored(1)]);
        let start = Instant::now();
        track(&[event()], &options(&server.origin)).unwrap();
        assert!(start.elapsed() >= Duration::from_secs(1));
        let requests = server.finish();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].body, requests[1].body);
    }

    #[test]
    fn a_network_error_after_3_attempts() {
        // A port that nothing listens on: bound, then closed.
        let origin = Silent::start().origin;
        let start = Instant::now();
        let error = track(&[event()], &options(&origin)).unwrap_err();
        assert!(start.elapsed() >= Duration::from_secs(3));
        let Error::Network(cause) = &error else {
            panic!("{error:?}");
        };
        assert!(!cause.is_empty());
        assert!(
            error
                .to_string()
                .starts_with("Ottertrail: the instance could not be reached after 3 attempts: "),
            "{error}"
        );
        assert!(!format!("{error}{error:?}").contains(&key()[3..]));
    }

    #[test]
    fn other_answers_are_not_sent_again() {
        for (status, body, code, message) in [
            (
                400,
                r#"{"error":"bad_event","message":"An event has a name that it cannot have."}"#,
                Some("bad_event"),
                Some("An event has a name that it cannot have."),
            ),
            (
                401,
                r#"{"error":"unknown_key","message":"No project has this key."}"#,
                Some("unknown_key"),
                Some("No project has this key."),
            ),
            (403, r#"{"error":"refused"}"#, Some("refused"), None),
            (404, r#"{"message":"Not Found"}"#, None, Some("Not Found")),
            (413, "", None, None),
            (
                400,
                &format!(r#"{{"error":"{}"}}"#, "x".repeat(70_000)),
                None,
                None,
            ),
            (500, "<html>Bad gateway</html>", None, None),
            (302, "", None, None),
            (200, r#"{"stored":1,"tooOld":0,"ignored":0}"#, None, None),
        ] {
            let server = Server::start(vec![Answer::json(status, body)]);
            let error = track(&[event()], &options(&server.origin)).unwrap_err();
            assert_eq!(
                error,
                Error::Http {
                    status,
                    code: code.map(str::to_owned),
                    message: message.map(str::to_owned),
                },
                "{status}"
            );
            assert_eq!(server.finish().len(), 1);
        }
    }

    #[test]
    fn a_redirect_is_not_followed() {
        let server = Server::start(vec![Answer::Http(
            307,
            vec![(
                "Location",
                "https://example.com/api/server-events".to_owned(),
            )],
            String::new(),
        )]);
        let error = track(&[event()], &options(&server.origin)).unwrap_err();
        assert!(
            matches!(error, Error::Http { status: 307, .. }),
            "{error:?}"
        );
        assert_eq!(server.finish().len(), 1);
    }

    #[test]
    fn a_202_without_counts_is_an_error() {
        let server = Server::start(vec![Answer::json(202, "{}")]);
        let error = track(&[event()], &options(&server.origin)).unwrap_err();
        assert!(
            matches!(error, Error::Http { status: 202, .. }),
            "{error:?}"
        );
        server.finish();
    }
}

mod timeouts {
    use super::*;

    fn late(answer: Answer) -> Answer {
        Answer::Late(Duration::from_millis(600), Box::new(answer))
    }

    #[test]
    fn a_late_answer_is_asked_for_again() {
        let server = Server::start(vec![late(Answer::stored(1)), Answer::stored(1)]);
        let start = Instant::now();
        let result = track(
            &[event()],
            &options(&server.origin).timeout(Duration::from_millis(200)),
        )
        .unwrap();
        assert_eq!(result.stored, 1);
        // 200 ms, then the wait of 1 s.
        let waited = start.elapsed();
        assert!(waited >= Duration::from_millis(1200), "{waited:?}");
        let requests = server.finish();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].body, requests[1].body);
    }

    #[test]
    fn timed_out_after_3_attempts() {
        let server = Server::start(vec![
            late(Answer::stored(1)),
            late(Answer::stored(1)),
            late(Answer::stored(1)),
        ]);
        let error = track(
            &[event()],
            &options(&server.origin).timeout(Duration::from_millis(200)),
        )
        .unwrap_err();
        assert_eq!(error, Error::TimedOut);
        assert_eq!(server.finish().len(), 3);
    }

    #[test]
    fn the_default_is_10_seconds() {
        // A 4-second answer arrives within the default.
        let server = Server::start(vec![Answer::Late(
            Duration::from_secs(4),
            Box::new(Answer::stored(1)),
        )]);
        assert_eq!(
            track(&[event()], &options(&server.origin)).unwrap().stored,
            1
        );
        assert_eq!(server.finish().len(), 1);
    }
}

mod results {
    use super::*;

    #[test]
    fn are_the_instances_counts() {
        let server = Server::start(vec![Answer::json(
            202,
            r#"{"stored":0,"tooOld":2,"ignored":3}"#,
        )]);
        let result: TrackResult = track(&vec![event(); 5], &options(&server.origin)).unwrap();
        assert_eq!((result.stored, result.too_old, result.ignored), (0, 2, 3));
        server.finish();
    }
}

mod errors {
    use super::*;

    #[test]
    fn messages_of_answers() {
        for (error, message) in [
            (
                Error::Http {
                    status: 401,
                    code: Some("unknown_key".to_owned()),
                    message: Some("No project has this key.".to_owned()),
                },
                "Ottertrail: the instance answered 401 unknown_key: No project has this key.",
            ),
            (
                Error::Http {
                    status: 502,
                    code: None,
                    message: None,
                },
                "Ottertrail: the instance answered 502",
            ),
            (
                Error::TimedOut,
                "Ottertrail: the instance did not answer in time, after 3 attempts",
            ),
        ] {
            assert_eq!(error.to_string(), message);
        }
    }

    #[test]
    fn every_check_has_a_message_that_starts_with_ottertrail() {
        for error in [
            Error::EventCount,
            Error::EventName,
            Error::ReservedEventName,
            Error::EventId,
            Error::OccurredAt,
            Error::Path,
            Error::TooManyProperties,
            Error::PropertyName,
            Error::PropertyValue,
            Error::PropertiesSize,
            Error::Environment,
            Error::Release,
            Error::ZeroTimeout,
            Error::MissingHost,
            Error::InvalidHost,
            Error::Network("io: Connection refused".to_owned()),
        ] {
            let message = error.to_string();
            assert!(message.starts_with("Ottertrail: "), "{message}");
            assert!(!message.contains('\u{2014}'), "{message}");
        }
    }
}
