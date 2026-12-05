use ottertrail::{Error, sign_user_id_with_key};

const SIGNATURE_42: &str = "f9ce1dc62773e0138b4971fbc75acaf0986230df854d6e38a0f2758850c4cb87";

// Built from parts, so that secret scanners do not take it for a real key.
fn key() -> String {
    format!("sk_{}", "0123456789abcdef".repeat(4))
}

fn sign(user_id: &str) -> Result<String, Error> {
    sign_user_id_with_key(user_id, &key())
}

mod test_vectors {
    use super::*;

    #[test]
    fn signs_the_shared_vectors() {
        for (user_id, signature) in [
            ("42", SIGNATURE_42),
            (
                "user@example.com",
                "4a1777f1ad4fb8ee4b44e04b5081e89d8c75aabca731fa56ac80f0c2151f73f4",
            ),
            (
                "Zoë 🦦",
                "2f8475f9513fbc564fd2780ed4a1b2d78af6c8ea0a549112310cdc2a87914982",
            ),
        ] {
            assert_eq!(sign(user_id).as_deref(), Ok(signature), "{user_id:?}");
        }
    }

    #[test]
    fn an_integer_is_signed_as_its_text() {
        assert_eq!(sign(&42.to_string()).as_deref(), Ok(SIGNATURE_42));
    }

    #[test]
    fn the_id_is_trimmed_first() {
        for user_id in ["  42 ", " \u{3000}\u{FEFF}42 \t", "\t42\n"] {
            assert_eq!(sign(user_id).as_deref(), Ok(SIGNATURE_42), "{user_id:?}");
        }
    }
}

mod user_id {
    use super::*;

    #[test]
    fn trims_what_javascript_trims_and_nothing_else() {
        let whitespace = [
            '\u{9}', '\u{A}', '\u{B}', '\u{C}', '\u{D}', '\u{20}', '\u{A0}', '\u{1680}',
            '\u{2000}', '\u{2001}', '\u{2002}', '\u{2003}', '\u{2004}', '\u{2005}', '\u{2006}',
            '\u{2007}', '\u{2008}', '\u{2009}', '\u{200A}', '\u{2028}', '\u{2029}', '\u{202F}',
            '\u{205F}', '\u{3000}', '\u{FEFF}',
        ];
        for c in whitespace {
            assert_eq!(
                sign(&format!("{c}42{c}")).as_deref(),
                Ok(SIGNATURE_42),
                "{c:?}"
            );
        }
        // Rust's trim removes U+0085, but JavaScript's keeps it, and it is a control character.
        assert_eq!(sign("\u{85}42"), Err(Error::UserIdControlCharacter));
        // Neither trim removes these, and they are not control characters: signed as they are.
        assert_eq!(
            sign("\u{200B}42").as_deref(),
            Ok("9ad3a21c3a42624136486c706c4795fe93751310167443c5b869cda06a648d81"),
        );
        assert_eq!(
            sign("\u{180E}42").as_deref(),
            Ok("51a11009051156fea999044bcfe29239a35329cff0160236385089e4e4d16b12"),
        );
    }

    #[test]
    fn accepts_200_utf16_code_units_and_refuses_201() {
        let otters = "🦦".repeat(100);
        assert_eq!(
            sign(&otters).as_deref(),
            Ok("9459932d8d9f8e31a6e47c399f21e1d31103b02f8c91c45ff54be8a04fb6d533"),
        );
        assert_eq!(sign(&format!("{otters}a")), Err(Error::UserIdLength));

        assert!(sign(&"a".repeat(200)).is_ok());
        assert_eq!(sign(&"a".repeat(201)), Err(Error::UserIdLength));
        // Two bytes in UTF-8, but one UTF-16 code unit.
        assert!(sign(&"é".repeat(200)).is_ok());
        assert_eq!(sign(&"é".repeat(201)), Err(Error::UserIdLength));
    }

    #[test]
    fn counts_the_length_after_trimming() {
        let long = "a".repeat(200);
        assert_eq!(sign(&format!(" {long} ")), sign(&long));
    }

    #[test]
    fn refuses_an_empty_or_blank_id() {
        for user_id in ["", "   ", "\n\t", "\u{FEFF}", "\u{3000}\u{2028}"] {
            assert_eq!(sign(user_id), Err(Error::UserIdLength), "{user_id:?}");
        }
    }

    #[test]
    fn refuses_control_characters() {
        for user_id in [
            "a\u{0}b", "a\nb", "a\rb", "a\u{1B}b", "a\u{7F}b", "a\u{80}b", "a\u{85}b", "a\u{9F}b",
            "\u{0}",
        ] {
            assert_eq!(
                sign(user_id),
                Err(Error::UserIdControlCharacter),
                "{user_id:?}"
            );
        }
    }

    #[test]
    fn a_surrogate_cannot_reach_it() {
        // A Rust string is valid UTF-8, which has no surrogates, so an unpaired one never makes a
        // `&str` to pass.
        assert_eq!(char::from_u32(0xD83D), None);
        assert!(String::from_utf16(&[0x61, 0xD83D, 0x62]).is_err());
        assert!(String::from_utf16(&[0x61, 0xDCA6]).is_err());
    }

    #[test]
    fn signs_integers_at_and_beyond_javascript_safe_range_as_their_text() {
        // In JavaScript, these are only exact as strings, which is how `data-user-id` sends them.
        for (user_id, signature) in [
            (
                9_007_199_254_740_991_i64.to_string(),
                "11cdf1320502b08051010327f1a3d1b0515421b9177d86a76f3a976dd329f634",
            ),
            (
                (-9_007_199_254_740_991_i64).to_string(),
                "171491c6d7a5b67c82a38bd83ea5778ead004f24665afec3f23dcac8c3665dfc",
            ),
            (
                9_007_199_254_740_992_i64.to_string(),
                "56dea6f41e301e1e103ce5dd37c5b8375064c8bef35bdd2d9829b9beb8e6c80d",
            ),
            (
                u64::MAX.to_string(),
                "41c71ce95b06251f12fd9e1d1075946d5e8a2208c0c6a0c5c96860c24b2fb038",
            ),
        ] {
            assert_eq!(sign(&user_id).as_deref(), Ok(signature), "{user_id}");
        }
        assert_eq!(sign(&0.to_string()), sign("0"));
        assert_eq!(sign(&(-7).to_string()), sign("-7"));
    }
}

mod secret_key {
    use super::*;

    #[test]
    fn says_when_the_key_is_empty() {
        assert_eq!(
            sign_user_id_with_key("42", ""),
            Err(Error::MissingSecretKey)
        );
    }

    #[test]
    fn refuses_an_invalid_key_and_never_shows_it() {
        let key = key();
        let invalid = [
            key[3..].to_owned(), // without its prefix
            format!("sk_{}", key[3..].to_uppercase()),
            format!("SK_{}", &key[3..]),
            format!("{key}0"),
            key[..key.len() - 1].to_owned(),
            format!("pk_{}", &key[3..]),
            format!(" {key}"),
            format!("{key}\n"),
            format!("sk_{}", "g".repeat(64)),
            format!("{}é", &key[..key.len() - 2]), // 67 bytes, but not all hex
            "sk_not-a-secret-key".to_owned(),
        ];
        for secret_key in invalid {
            let error = sign_user_id_with_key("42", &secret_key).unwrap_err();
            assert_eq!(error, Error::InvalidSecretKey);
            let part: String = secret_key.chars().skip(3).take(17).collect();
            for text in [
                error.to_string(),
                format!("{error:?}"),
                format!("{error:#?}"),
            ] {
                assert!(!text.contains(secret_key.trim()), "{text}");
                assert!(!text.contains(&part), "{text}");
            }
        }
    }

    #[test]
    fn an_invalid_user_id_is_reported_before_the_key() {
        assert_eq!(sign_user_id_with_key("", "x"), Err(Error::UserIdLength));
        assert_eq!(
            sign_user_id_with_key("a\nb", ""),
            Err(Error::UserIdControlCharacter)
        );
        assert_eq!(ottertrail::sign_user_id(""), Err(Error::UserIdLength));
    }
}

mod errors {
    use super::*;

    #[test]
    fn messages() {
        for (error, message) in [
            (
                Error::UserIdLength,
                "Ottertrail: the user ID must be 1 to 200 characters after trimming",
            ),
            (
                Error::UserIdControlCharacter,
                "Ottertrail: the user ID must not contain control characters",
            ),
            (
                Error::MissingSecretKey,
                "Ottertrail: no secret key; pass it to sign_user_id_with_key(), or set OTTERTRAIL_SECRET_KEY",
            ),
            (
                Error::InvalidSecretKey,
                "Ottertrail: the secret key is not valid; use the project's secret key: sk_ followed by 64 lower-case hex characters",
            ),
        ] {
            assert_eq!(error.to_string(), message);
        }
    }

    #[test]
    fn is_a_standard_error_that_threads_can_share() {
        fn check<E: std::error::Error + Send + Sync + 'static>(
            error: E,
        ) -> Box<dyn std::error::Error> {
            Box::new(error)
        }
        assert!(check(Error::InvalidSecretKey).source().is_none());
    }
}
