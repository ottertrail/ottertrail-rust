# ottertrail

The Rust SDK for [Ottertrail](https://ottertrail.dev), web analytics and error tracking.

It runs on your server, and does three things:

- `sign_user_id()` signs the ID of a signed-in user, so that Ottertrail can trust that the ID came from you.
- `track()` sends events of signed-in users from your server, such as a payment or a cancelled subscription. See [Send events from your server](#send-events-from-your-server).
- `ottertrail::api::Client` reads and changes your instance's data through its API. See [Use the API](#use-the-api).

## Install

```sh
cargo add ottertrail
```

It depends on two RustCrypto crates, `hmac` and `sha2`, because Rust's standard library has no HMAC-SHA256. `track()` and the API's client send their requests with `ureq`, a small blocking HTTP client, with rustls for TLS. It writes and reads JSON with `serde_json`, and makes event IDs with `uuid`. The API documentation is on [docs.rs](https://docs.rs/ottertrail).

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
6. Once your site sends a signature with every user ID, open General in the project's settings. Under Signed user IDs, turn on "Require signed user IDs". Events with a missing or wrong signature are still stored, without the user ID.
7. To check it, sign in as a user who has not used the site before. The user shows on the Users page only when the signature is correct.

## `sign_user_id(user_id)`

Returns `Result<String, ottertrail::Error>`. The signature is 64 lower-case hex characters: the HMAC-SHA256 of the trimmed ID, keyed with the project's secret key from the `OTTERTRAIL_SECRET_KEY` environment variable. The variable is read on each call.

`sign_user_id_with_key(user_id, secret_key)` does the same with a key that you pass. It never reads the variable.

- `user_id`: the user's ID as text. It is trimmed first, as the tracker trims it. For an integer ID, pass its text: `user.id.to_string()`.
- `secret_key`: the project's secret key, `sk_` followed by 64 lower-case hex characters, from the project's settings.

Put the signature in the page beside the ID: in `data-user-signature` on the tracker's script tag, or as the second argument of `ottertrail.identify(id, signature)`. In `identify()`, pass an integer ID as a string: the tracker refuses a JavaScript number above 2^53 - 1.

After your site sends signatures, turn on "Require signed user IDs" in the project's settings. Events with a missing or wrong signature are still stored, without the user ID.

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

## Send events from your server

`track()` sends events of your signed-in users from your server: what happens there and not in the browser, such as a payment, a renewal, or a cancelled subscription. Each event belongs to a user. It needs the project's secret key, and no signature.

```rust
use ottertrail::{Event, Options};

let result = ottertrail::track(
    &[Event::new("subscription_started", &user.id)
        .property("plan", "team")
        .property("seats", 5)
        .path("/checkout")],
    &Options::new().release("api@2.3.0"),
)?;
println!("{} stored", result.stored);
```

Set two variables in your server's environment. Keep the key out of browser code and out of source control:

```sh
export OTTERTRAIL_HOST=https://your-instance.ottertrail.app
export OTTERTRAIL_SECRET_KEY=sk_...
```

The events show in the project's Users page and on each user's page, in Retention, and in Custom events. They are not in Web analytics, Funnels, or Experiments, which count visitors and visits: an event from a server has neither.

`track()` blocks until the instance answers. In async code, call it with `tokio::task::spawn_blocking` or your runtime's equivalent.

### Events

`track(events, &options)` sends 1 to 50 events in one request. Make each one with `Event::new(name, user_id)`:

- `name`: 1 to 200 characters, without control characters. These names are the tracker's, and are refused: `pageview`, `engagement`, `experiment`, `error`, `outbound_link`, `file_download`, `not_found`, and `vitals`.
- `user_id`: text or an integer. It is trimmed and checked as `sign_user_id()` does: 1 to 200 characters after trimming, on one line.

Then add what you need:

- `.property(name, value)`: up to 30 properties. A name has 1 to 100 characters. A value is text of up to 500 characters, a finite number, a boolean, or null (`Value::NULL` or `None`). All of them together are at most 8 KB as JSON.
- `.path(path)`: the page that the event belongs to, such as `/checkout`. It starts with one `/`, and has up to 2,048 characters. The instance keeps the path only, and drops a query or a fragment.
- `.occurred_at(time)` or `.occurred_at_millis(ms)`: when it happened, as a `SystemTime` or in milliseconds since 1970. Without it, the time of the call. The instance does not store an event that is more than 24 hours old, and refuses one that is more than 5 minutes ahead of its clock.
- `.id(uuid)`: the event's ID. Without it, `track()` makes a random UUID for each event on each call. The instance stores an event once for each ID, so give your own ID when a later call might send the same event again, such as a job that can run twice.

Lengths are counted as JavaScript counts them, in UTF-16 code units, except for the name and the release, which count characters.

### Options

Every option has a default. `Options::new()` uses them all.

- `.host(url)`: the instance's address, where its dashboard opens, such as `https://your-instance.ottertrail.app`. Default: `OTTERTRAIL_HOST`. It must be https, or http for `localhost`, `127.0.0.1`, or `[::1]`, with no path. A slash at the end is fine.
- `.secret_key(key)`: the project's secret key. Default: `OTTERTRAIL_SECRET_KEY`.
- `.environment(name)`: such as `staging`. 1 to 64 letters, digits, `.`, `_`, or `-`, starting with a letter or a digit. Default: production.
- `.release(release)`: such as `api@2.3.0`. 1 to 200 characters, without spaces or control characters. Default: none.
- `.timeout(duration)`: how long one attempt can take. Default: 10 seconds.

An empty host or key is not replaced by the variable. The debug output of `Options` never shows the key.

### The result

`track()` returns a `TrackResult` with three counts:

- `stored`: the events that the instance stored. An event that a retry sent again counts here too, and is stored once.
- `too_old`: the events that were not stored because they happened more than 24 hours ago.
- `ignored`: the events that were not stored because of the instance's plan: it is over its events for the month or its disk limit, or its subscription ended.

### Retries

After a network error, a timeout, or the answers 429 (too many requests) and 503 (unavailable), `track()` sends the same request again, up to 3 attempts in all. Before each new attempt, it waits for the time in the instance's `Retry-After` header, up to 30 seconds. Without the header, it waits 1 second, then 2 seconds. The events keep their IDs, so the instance stores each one once.

### Errors

`track()` checks every event and option before it sends anything. A problem returns an `ottertrail::Error`, and nothing is sent:

- `EventCount`: no events, or more than 50.
- `EventName`, `ReservedEventName`: the name is not valid, or is one of the tracker's.
- `UserIdLength`, `UserIdControlCharacter`: as for `sign_user_id()`.
- `EventId`: the ID is not a UUID.
- `OccurredAt`: the time is before 1970, or too far in the future.
- `Path`: the path does not start with one `/`, or is too long.
- `TooManyProperties`, `PropertyName`, `PropertyValue`, `PropertiesSize`: a property is not valid, or there are too many.
- `Environment`, `Release`, `ZeroTimeout`: an option is not valid.
- `MissingHost`, `InvalidHost`: there is no instance address, or it is not valid.
- `MissingSecretKey`, `InvalidSecretKey`: as for `sign_user_id()`.

Once it sends the request, these errors can come back:

- `Http { status, code, message }`: the instance answered with an error, and stored nothing. `code` and `message` are the instance's, such as `unknown_key` for a key that no project has, `bad_event` for an event that it refused, or `too_many` and `unavailable` after the last attempt.
- `Network(cause)`: the last attempt could not reach the instance.
- `TimedOut`: the last attempt took longer than the timeout.

No error contains the secret key, in its message or in its debug output, so you can log them.

## Use the API

`ottertrail::api::Client` calls the instance's API at `/api/v1` with an API key. The key belongs to a person, and works at that person's level, in every project that the person can open.

1. In Ottertrail, open the account's menu at the bottom of the rail, then API keys. Press Create key. Choose Read only or Read and write, then copy the key.
2. Set two variables in your server's environment. Keep the key out of browser code and out of source control:

   ```sh
   export OTTERTRAIL_HOST=https://your-instance.ottertrail.app
   export OTTERTRAIL_API_KEY=otk_...
   ```

3. List the projects, then read Web analytics of the first project for the last 30 days:

   ```rust
   use ottertrail::api::Client;

   // Reads OTTERTRAIL_HOST and OTTERTRAIL_API_KEY.
   let client = Client::new()?;
   let projects = client.list_projects()?;
   let project_id = projects["projects"][0]["id"].as_str().unwrap_or_default();
   let report = client.web_analytics(project_id, &[("period", "30d"), ("country", "MY")])?;
   println!("{}", report["current"]);
   ```

The [API reference](https://ottertrail.dev/docs/api) has a page for each operation, with its parameters and an example answer.

### Methods

The client has one method for each operation of the API. The method's name is the operation's `operationId`, such as `list_projects`, `web_analytics`, or `update_check`.

- Path parameters come first, in the path's order, as `&str`. The client percent-encodes them.
- Query parameters are a slice of pairs, `&[(&str, &str)]`. To send a filter with more values, repeat its name: `&[("country", "MY"), ("country", "SG")]`. Pass `&[]` for a request without parameters.
- A body is any value that implements `serde::Serialize`, such as `serde_json::json!({ "name": "Shop" })` or a struct of your own. The client sends it as JSON.

Each method returns a `serde_json::Value`. A later version of the API can add fields to an answer. The `Value` keeps the new fields, so your code continues to work. To read an answer into a type of your own, use `ottertrail::api::decode`. Do not put `#[serde(deny_unknown_fields)]` on that type.

The crate re-exports `serde_json` as `ottertrail::serde_json`, at the version that the client uses.

### Settings

`Client::new()` uses the defaults. `Client::builder()` sets them:

- `.host(url)`: the instance's address, where its dashboard opens. Default: `OTTERTRAIL_HOST`. The same rules apply as for `track()`. After the instance moves to a domain of its own, use that domain. The client does not follow the redirect from the old address.
- `.api_key(key)`: the API key, `otk_` followed by 64 lower-case hex characters. Default: `OTTERTRAIL_API_KEY`.
- `.timeout(duration)`: how long one attempt can take. Default: 10 seconds.

`.build()` checks the settings. It does not send a request. The variable does not replace an empty host or key. The debug output of the client and its builder never shows the key.

The client blocks until the instance answers. In async code, call it with `tokio::task::spawn_blocking` or your runtime's equivalent.

### Access

A key with Read only access uses the read operations. A key with Read and write access also creates and changes data. The documentation of each method that needs Read and write says so. A key never deletes data. The client does not have delete methods.

### Retries

The client sends a GET, PUT, or PATCH request again after a network error, a timeout, or the answers 429, 502, 503, and 504. It sends a POST request again only after 429, because the instance refuses that request before it does any work. A request gets 3 attempts at most. Before each new attempt, the client waits for the time in the `Retry-After` header, up to 30 seconds. Without the header, it waits 1 second, then 2 seconds.

### Errors

Each method returns an `ottertrail::api::Error`, which implements `std::error::Error`:

- `MissingApiKey`, `InvalidApiKey`, `MissingHost`, `InvalidHost`, `ZeroTimeout`: a setting is not valid. `build()` returns these errors.
- `Body(reason)`: the body could not be written as JSON. The client did not send the request.
- `Http { status, code, message }`: the instance refused the request. `code` and `message` are the instance's, such as `read_only` for a Read only key on a Read and write operation. [API keys](https://ottertrail.dev/docs/instance/api-keys) lists the codes.
- `NotJson { status }`: the instance answered 2xx with a body that is not JSON.
- `Network { attempts, cause }`: the last attempt could not reach the instance.
- `TimedOut { attempts }`: the last attempt took longer than the timeout.
- `Decode(reason)`: `decode()` could not read the answer into your type.

No error contains the API key, in its message or in its debug output, so you can log them.

### Limits

- All of a person's keys share 100 requests an hour on Hobby, and 300 on other plans. Above that, the instance answers 429.
- A Read and write key makes at most 30 changes an hour. All API keys of the instance together make at most 100 changes an hour. A change is a POST, PUT, or PATCH request. Above the limit, the instance answers 429 `too_many_requests`.
- The answers are JSON values, without types. Typed models for each answer come in a later version.
- The client is blocking. It does not have async methods.
- An answer can have at most 64 MiB.

## Rust versions

Rust 1.88 and later, the `rust-version` in `Cargo.toml`. Each version is tested on the latest stable Rust and on Rust 1.88. Raising the minimum is a minor version change.

## License

[MIT](LICENSE)
