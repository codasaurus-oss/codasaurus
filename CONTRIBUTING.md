# Contributing to Codasaurus

Thank you for your interest in improving Codasaurus. This document explains how to set up a development environment, what we expect in pull requests, and how contributions are licensed.

> **Security issues:** use [private vulnerability reporting](https://github.com/codasaurus-oss/codasaurus/security/advisories/new) or email `iam@thelohit.in`; do not open a public issue or PR.

## Code of conduct

Be respectful and constructive. Harassment, spam, or bad-faith contributions will be rejected. Maintainers may close issues or PRs that ignore this bar.

## Ways to contribute

| Kind | How |
| ---- | --- |
| Bug report | [GitHub Issues](https://github.com/codasaurus-oss/codasaurus/issues) with steps to reproduce, version (`codasaurus version`), and environment |
| Docs fix | PR against `main` (Settings paths, env vars, and schema versions drift easily—please keep them accurate) |
| Feature | Open an issue first for anything larger than a small UX or API tweak |
| Fix / patch | Focused PR with tests or a clear manual test plan |

## Development environment

### Prerequisites

| Tool | Version |
| ---- | ------- |
| Rust | **1.90+** (pinned in [`rust-toolchain.toml`](rust-toolchain.toml)) |
| Node.js | **26+** (dashboard; CI uses 26) |
| PostgreSQL | **19+** with pgvector (local or Docker Compose) |
| Docker / Compose | Optional, recommended for Postgres |

### Clone and run (API + dashboard from the binary)

```bash
git clone --recurse-submodules https://github.com/codasaurus-oss/codasaurus.git
cd codasaurus
cp .env.example .env          # optional; Compose defaults work locally
docker compose up -d postgres
export DATABASE_URL="postgres://codasaurus:codasaurus@127.0.0.1:5432/codasaurus"
cargo run -- serve --port 3000
```

Open [http://localhost:3000](http://localhost:3000) and complete the onboarding wizard if this is a fresh database.

### Dashboard

The dashboard is a git submodule at `codasaurus-frontend/`, pointing at [codasaurus-frontend](https://github.com/codasaurus-oss/codasaurus-frontend). Initialize it and run:

```bash
git submodule update --init codasaurus-frontend
cd codasaurus-frontend
npm ci
CODASAURUS_API=http://127.0.0.1:3000 npm run dev
```

The Docker image builds that repository and serves the output; a plain `cargo build` produces an API-only binary.

### Useful commands

```bash
# Format + lint (must pass CI)
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings

# Tests — the suite refuses DATABASE_URL and requires a dedicated disposable database
export CODASAURUS_TEST_DATABASE_URL="postgres://codasaurus:codasaurus@127.0.0.1:5432/codasaurus_test"
cargo test --locked

# Security and release checks
cargo audit --ignore RUSTSEC-2023-0071 --ignore RUSTSEC-2026-0459 --ignore RUSTSEC-2026-0387
cargo-deny check licenses bans sources
cargo build --release --locked

# Dashboard (from codasaurus-frontend/)
npm ci && npm run lint && npm test && npm run build
```

The ignore flags are documented in `.github/workflows/ci.yml`. CI also lints workflows with actionlint and builds the Docker image.

Every non-merge commit must carry a `Signed-off-by:` line (`git commit -s`); the CI DCO job enforces it.

### LLM gateway (LiteLLM)

`docker compose up -d` starts the `litellm` sidecar alongside Postgres and Redis. Configure providers, models, credentials and the daily budget through Codasaurus onboarding or **Settings → LLM**. Codasaurus uses `LITELLM_MASTER_KEY` only for management calls; inference uses the model-scoped virtual key stored in the Codasaurus database. `litellm.config.yaml` carries gateway runtime settings only.

LiteLLM uses a dedicated database on the same Postgres server. `LITELLM_SALT_KEY` cannot be rotated in place because doing so makes stored provider keys unreadable.

## Pull request guidelines

### Before you open a PR

1. Rebase onto `main` so CI starts from a current tip.
2. Run the checks above locally.
3. Update docs when you change user-facing behavior, env vars, Settings IA, or schema.
4. Add or adjust tests for non-trivial Rust logic when practical.

### PR shape

- **Small and focused.** One concern per PR when possible.
- **Match existing style.** Prefer the patterns already in `src/`; avoid drive-by refactors.
- **Describe the why.** Summary + test plan in the PR body (what you ran, what to click in the dashboard).
- **Green CI before review.** All jobs in `.github/workflows/ci.yml` must pass, including the Dashboard job.
- **Signed commits.** Every non-merge commit needs `Signed-off-by:` (`git commit -s`).
- **No secrets.** Never commit `.env`, private keys, API tokens, or research dumps.

### Commit messages

Prefer short, imperative subjects in the style already used on `main`:

```text
fix: pin settings nav on scroll
docs: fix setup and configuration links
```

Optional body for non-obvious context. [Conventional Commits](https://www.conventionalcommits.org/) prefixes (`feat:`, `fix:`, `docs:`, `perf:`, `chore:`) are preferred: release-please derives the changelog from them.

### Changelog

Releases and changelog entries are generated from Conventional Commit messages by release-please, so write the commit subject accordingly and do not edit a changelog by hand.

## Brand assets

The supplied pack is the source of truth. Dashboard variants live in `codasaurus-frontend/public/brand/light/` and `codasaurus-frontend/public/brand/dark/`; `assets/` mirrors the files GitHub renders (`logo.svg`, `logo-dark.svg`, `logo.png`, `review-banner.svg`).

Use the supplied SVGs unchanged. Do not recolour, invert, apply CSS filters, crop, or redraw them. The wordmark is outlined artwork, not a font, so do not re-set the name in a typeface.

Theming is per surface:

- The dashboard mark renders both variants and follows the app's `.dark` class.
- Tab icons follow `prefers-color-scheme` in `index.html`.
- Three surfaces cannot switch and stay on one file: the web app manifest (`public/brand/manifest.webmanifest`, light set only), the iOS home-screen icon (captured once when added to the home screen), and the GitHub App badge (`assets/logo.png`). Treat these as limits, not bugs.

To add an asset, put it in both theme directories and reference it with an explicit path. Do not share one file across themes or fake a variant with a filter.

The documentation site is a separate repository (`codasaurus-oss/docs`), so its pages are not edited here.

## Project layout (orientation)

| Repository | Role |
| ---- | ---- |
| `codasaurus` (this repo) | Rust binary: webhooks, queue, detectors, LLM, API, deployment |
| [codasaurus-frontend](https://github.com/codasaurus-oss/codasaurus-frontend) | React 19 + TypeScript dashboard |
| [docs](https://github.com/codasaurus-oss/docs) | Documentation site |

## License

Codasaurus is licensed under **[AGPL-3.0-or-later](LICENSE)** with additional attribution requirements under AGPL §7 (keep credit to the project and author).

By submitting a contribution, you agree that your changes are licensed under the same terms, and that you have the right to submit them under that license.

## Questions

- Product / docs: open a GitHub Discussion or Issue
- Security: [private vulnerability reporting](https://github.com/codasaurus-oss/codasaurus/security/advisories/new) or `iam@thelohit.in`
