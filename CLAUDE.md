# Working in this repository

This repository is the brain service, `bmo-brain`: an agent's long-term memory as a service. It keeps many
brains, each an account's and one agent's, as subjects, layers and versioned memories its agent writes as it
reads, hands a turn its recall block, renders a persona, and moves a brain in and out as a brain file;
`docs/design.md` states the shape. It serves them over HTTP and publishes its own events. It never executes,
and calls one unit, the receiver, to wake an agent for a promise. It publishes its client,
`bmo-brain-client`, and its harness plugin, `brain-harness`: the MCP server its binary starts as
`bmo-brain mcp` and the skill under `skills/`. It is an upstream: bmo-chat's `docs/conventions.md` holds the
rules it keeps.

## Rules

- **A document is optional.** Where one is written, it states concise structural facts and goals only, as
  "feature A works through B"; an existing one that says far more may be cut down to that.
- **No `bmo-*` dependency but the base libraries** `bmo-app-mcp`, `bmo-app-openapi`, `bmo-app-settings`,
  `bmo-app-testing`, `bmo-app-transport`, `bmo-chain`, `bmo-chat`, `bmo-chat-client` and `bmo-ui`, and this
  repository's own crates. Another unit is reached over HTTP on the road the
  transport gives it. The testbed's `dependencies` check fails on any other.
- **English only** in code, comments, strings, tests and documents, and in commit messages. What a machine
  reads is a status code and a kebab-case code; the sentence beside it is English. The README alone also comes
  translated, as `README.ko.md`, `README.ja.md` and `README.zh-CN.md` beside it, each kept to the English one.
- **No personal data** in code, comments, documents, test fixtures or commits: no agent, owner, host or
  company name, mail address, telephone number, home path, token or private network address. Tests use
  neutral names such as `writer-a` and `room:a`. `docs/PERSONAL-DATA.md` states the rule, and
  the testbed's `personal-data` check names the file, line and kind of each value it finds.
- **Tests live in `tests/`.** A crate's tests are in its own `tests/`; checks that span the repository and the
  service's own tests are in the root `tests/`. No test module sits in `src/`.
- **No directory named after its parent** (no `x/x`), and **only Cargo manifests at the root**: the root
  `Cargo.toml` is the workspace and also the service's package.

## Checks

A change moves through three stages in order:

1. Writing: `cargo check --workspace --all-targets`.
2. Review: read the whole diff against what the change is for and the document governing it, then
   `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --all --check` (108 columns,
   2-space indentation, as `rustfmt.toml` sets).
3. Verification: the test targets the change touched, then `cargo test --workspace` once, the Cargo suite
   `testbed.toml` declares.

The version is the set's, read off the git tag when a build is made: the testbed hands it to the build as
`BMO_VERSION`, and the health, the MCP server and `--version` answer it (bmo-chat's `docs/conventions.md`,
「Versions」). The manifests' versions and the OpenAPI document's are a placeholder that never moves; no change
moves a version. The testbed's declaration, `testbed.toml`, carries none.
