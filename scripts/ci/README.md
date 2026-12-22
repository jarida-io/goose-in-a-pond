# CI notes

## Dependencies

`jarida-io/llama-cpp-rs-giap`, which `pond-adapters-local-inference` takes
`llama-cpp-2` from, is public. The Rust and live-test jobs therefore fetch every
dependency with plain `cargo fetch --locked` and need no secret. They run the
same on pull requests from forks, on pull requests from this repository and on
pushes.

Until 2026-12 that repository was private. CI then needed a
`CARGO_GITHUB_TOKEN` secret and a `GIT_ASKPASS` helper, and fork pull requests,
which get no secrets, skipped the Rust job. All of that is gone. If a dependency
ever becomes private again, restore it from the history of this file and
`.github/workflows/ci.yml` rather than reintroducing it ad hoc.

Fork pull requests still get no repository secrets and no OIDC token. Claude
Code Review skips them for that reason; comment `@claude review` to request a
review instead. This workflow uses `pull_request`, never `pull_request_target`.

## Triggers and gates

The CI `pull_request` event has no branch filter, so stacked PRs get the same
checks as PRs against `main`. `live-test-gate` runs the live test on pushes and
on pull requests whose diff touches a migration, `routes.rs`, `pond-server` or
the live-test scripts, and skips it with a notice otherwise.

`.github/workflows/security.yml` runs on pull requests, pushes to `main` and weekly: `cargo audit`,
`npm audit`, govulncheck and OSV for `native/pondnet`, gitleaks, and OSV over every lockfile
(`Cargo.lock`, `goose/Cargo.lock`, `pond-desktop`, `extensions/music`, `matter-server` and
`services/pondcredentials`).
