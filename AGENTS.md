# Working on Lane

Lane is a Rust 2024 binary crate. Start with `Cargo.toml` and `src/main.rs`.

## Collaboration

- Follow decisions the developer has already made. If an open question materially changes scope, user-visible behavior, or a public API, explain the trade-offs and ask before proceeding.
- Make routine implementation decisions independently. Mention assumptions that affect the result.
- Check `git status --short` before editing. Preserve unrelated work and keep the diff focused on the request.

## Rust conventions

- Prefer the standard library when it solves the problem cleanly. Explain why any new dependency is worth adding.
- Keep `main` focused on program setup and I/O as the application grows. Extract logic into functions that can be tested directly.
- Handle expected failures with useful error messages. Avoid panicking on invalid input or I/O errors.
- Add tests for changed behavior. For bug fixes, include a regression test that reproduces the failure when practical.

## Verification

Run these checks from the repository root after Rust changes.

```sh
cargo fmt --check
cargo test
cargo clippy --all-targets -- -D warnings
```

For changes to command-line behavior, also run `cargo run -- <args>` with representative arguments and check the output and exit status.

Review the final diff. Summarize what changed, which checks ran, and any failures or gaps in verification.
