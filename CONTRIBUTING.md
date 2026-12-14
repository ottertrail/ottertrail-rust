# Contributing

## Setup

You need Rust 1.88 or later, with `rustfmt` and `clippy` (`rustup component add rustfmt clippy`).

```sh
cargo fmt --check                                    # format
cargo clippy --locked --all-targets -- -D warnings   # lint
cargo test --locked                                  # tests and doc examples
RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps
cargo package --locked --list                        # the files that are published
```

`Cargo.lock` is committed, so that CI tests the same versions each time. `Cargo.toml` names the lowest version of each dependency, and `Cargo.lock` holds those versions.

CI runs the tests on the latest stable Rust and on the oldest supported Rust, `rust-version` in `Cargo.toml`. It checks format, lints, docs, and the package with the Rust in `RUST_VERSION` in `.github/workflows/ci.yaml` and `release.yaml`. Change both when you move to a newer Rust. To raise the oldest supported Rust, change `rust-version`, the version in CI's matrix, and the README together.

## The API's methods

`src/api/operations.rs` has one method of `ottertrail::api::Client` for each operation of the API. `tests/operations.rs` calls each of them against a local server. A test, `tests/openapi.rs`, makes both files from `tests/openapi.json`, a copy of the API's OpenAPI file. Do not edit the two files by hand. The test fails when either file is not what `tests/openapi.json` makes.

To update the methods to a newer API, copy its OpenAPI file, then make both files again:

```sh
curl -fsSL https://ottertrail.dev/openapi.json -o tests/openapi.json
OTTERTRAIL_REGENERATE=1 cargo test --test openapi
cargo test
```

Review the diff of the methods before you commit. A removed or renamed operation removes or renames a method, which is a breaking change.

## Commits

Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/), for example `feat: add track()` or `fix: trim tabs in user IDs`.

## Releasing

Versions follow [semantic versioning](https://semver.org/). The GitHub releases are the changelog: there is no `CHANGELOG.md`.

1. Change `version` in `Cargo.toml`, and run `cargo check`, which updates `Cargo.lock`. Commit both alone as `chore: release 0.1.0`.
2. Push the commit to `main`.
3. Wait until CI passes on that commit.
4. Push the tag: `git tag v0.1.0 && git push origin v0.1.0`.

The release workflow checks that the tag matches the version, then checks, tests, and packages the crate. It publishes the crate to crates.io with trusted publishing, and creates a GitHub release with generated notes. A version with a pre-release part, such as `0.2.0-beta.1`, is marked as a prerelease on GitHub. Cargo picks it only for a dependency that names a pre-release, such as `ottertrail = "0.2.0-beta.1"`.

A version that crates.io has already, such as one published by hand, is not published again: the workflow only creates its GitHub release. So a run that failed after publishing can run again.
