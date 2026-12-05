# ottertrail

The Rust SDK for [Ottertrail](https://ottertrail.dev), web analytics and error tracking.

Version 0.1 signs the ID of a signed-in user on your server, so that Ottertrail can trust that the ID came from you. It has two functions, `sign_user_id()` and `sign_user_id_with_key()`.

## Install

```sh
cargo add ottertrail
```

It depends on two RustCrypto crates, `hmac` and `sha2`, because Rust's standard library has no HMAC-SHA256. The API documentation is on [docs.rs](https://docs.rs/ottertrail).

## Quick start

Ottertrail's tracker can attach a signed-in user's ID to events. Anyone with the project's public key can send any user ID. This SDK signs IDs on your server, so Ottertrail can check them.

1. In Ottertrail, open the project's settings. On the General tab, under Keys, press Show beside the secret key, and copy it.
2. Set `OTTERTRAIL_SECRET_KEY` in your server's environment. Replace `sk_...` with the key you copied, then start or restart your app. Keep the key out of browser code and out of source control:

   ```sh
   export OTTERTRAIL_SECRET_KEY=sk_...
   ```

3. On your server, sign the signed-in user's ID when you render their page or return their sign-in details:

   ```rust
   // Reads the key from OTTERTRAIL_SECRET_KEY.
   let signature = ottertrail::sign_user_id(&user.id)?;
   ```

   This runs in a function that returns a `Result`. For an integer ID, pass `&user.id.to_string()`.

4. Update the tracker snippet from the General tab in your page template. Replace `USER_ID` with the signed-in user's ID, and `SIGNATURE` with the signature from step 3. Use your template's HTML escaping for the ID. Leave out both attributes for visitors who are not signed in:

   ```html
   <script defer src="https://your-instance.ottertrail.app/t.js" data-key="pk_..."
     data-user-id="USER_ID" data-user-signature="SIGNATURE"></script>
   ```

   In a single-page app, return the user ID and its signature from your server. Once the tracker has loaded, call `window.ottertrail?.identify(userId, signature)` after sign-in, and when a page load restores a signed-in session. Call `window.ottertrail?.reset()` at sign-out.

5. Open your site and sign in. The user shows on the project's Users page.
6. Once your site sends a signature with every user ID, open General in the project's settings. Under Signed user IDs, turn on "Only accept signed user IDs". Events with a missing or wrong signature are still stored, without the user ID.
7. To check it, sign in as a user who has not used the site before. The user shows on the Users page only when the signature is correct.

## `sign_user_id(user_id)`

Returns `Result<String, ottertrail::Error>`. The signature is 64 lower-case hex characters: the HMAC-SHA256 of the trimmed ID, keyed with the project's secret key from the `OTTERTRAIL_SECRET_KEY` environment variable. The variable is read on each call.

`sign_user_id_with_key(user_id, secret_key)` does the same with a key that you pass. It never reads the variable.

- `user_id`: the user's ID as text. It is trimmed first, as the tracker trims it. For an integer ID, pass its text: `user.id.to_string()`.
- `secret_key`: the project's secret key, `sk_` followed by 64 lower-case hex characters, from the project's settings.

Put the signature in the page beside the ID: in `data-user-signature` on the tracker's script tag, or as the second argument of `ottertrail.identify(id, signature)`. In `identify()`, pass an integer ID as a string: the tracker refuses a JavaScript number above 2^53 - 1.

After your site sends signatures, turn on "Only accept signed user IDs" in the project's settings. Events with a missing or wrong signature are still stored, without the user ID.

### Example with axum

```rust
use axum::{Router, response::Html, routing::get};

// Your own sign-in gives the signed-in user's ID, if there is one.
fn signed_in_user_id() -> Option<String> {
    Some("42".to_owned())
}

async fn page() -> Html<String> {
    let identity = match signed_in_user_id() {
        Some(user_id) => match ottertrail::sign_user_id(&user_id) {
            Ok(signature) => format!(
                r#" data-user-id="{}" data-user-signature="{signature}""#,
                escape_html(&user_id),
            ),
            // The error never contains the secret key, so it is safe to log.
            Err(error) => {
                eprintln!("{error}");
                String::new()
            }
        },
        None => String::new(),
    };

    Html(format!(
        r#"<!doctype html>
<html>
  <head>
    <script defer src="https://your-instance.ottertrail.app/t.js" data-key="pk_..."{identity}></script>
  </head>
  <body>Hello</body>
</html>"#
    ))
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

#[tokio::main]
async fn main() {
    let app = Router::new().route("/", get(page));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000").await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
```

Run it with the key in the environment:

```sh
OTTERTRAIL_SECRET_KEY=sk_... cargo run
```

### Keep the secret key on the server

Anyone who has the secret key can send events with any user ID. Use it only in server code. Never put it in code that runs in a browser (WebAssembly included), in a page, or in a public repository. The public key (`pk_...`) is the one that goes in the page.

### Errors

Both functions return an `ottertrail::Error`, which implements `std::error::Error`:

- `UserIdLength`: the trimmed ID is empty or longer than 200 characters. Characters are counted as JavaScript counts them, in UTF-16 code units: an emoji counts as 2.
- `UserIdControlCharacter`: the ID has a control character, such as a line break.
- `MissingSecretKey`: there is no secret key. The argument is empty, or `OTTERTRAIL_SECRET_KEY` is not set or is empty.
- `InvalidSecretKey`: the key is not `sk_` followed by 64 lower-case hex characters.

An invalid user ID is reported before a problem with the key. No error contains the secret key, in its message or in its debug output.

## Rust versions

Rust 1.88 and later, the `rust-version` in `Cargo.toml`. Each version is tested on the latest stable Rust and on Rust 1.88. Raising the minimum is a minor version change.

## License

[MIT](LICENSE)
