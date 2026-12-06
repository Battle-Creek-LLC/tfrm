# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.3.0] — 2026-12-06

### Added

- `tfrm runs start -m TEXT` — queue a new run on the workspace through
  `POST /api/v2/runs` and print its id and status (table or
  `--format json`). The request never sets `auto-apply` and the command
  offers no flag for it: the run plans, then waits for a separate
  `tfrm runs apply` (unless the workspace itself has auto-apply on).
  `--plan-only` queues a speculative plan that can never be applied.
  An empty message is a usage error (exit 2); a 403 names the missing
  permission (exit 3).

## [0.2.0] — 2026-12-02

### Added

- `tfrm vars set KEY [VALUE]` — create or update a workspace variable.
  Terraform variables by default, `--env` for environment variables;
  `--hcl`/`--no-hcl`, `--sensitive`, and `-d/--description` set
  attributes, and on update only the flags passed change. The value
  comes from the argument, `--stdin`, or a prompt that is hidden for
  sensitive variables. Non-sensitive updates print `old → new`; an
  update that would change nothing sends no request. Sensitive values
  never reach any output, including `--format json`.

### Security

- Updated dependencies to patched releases for RustSec advisories
  published since 0.1.0, including rustls (RUSTSEC-2026-0285,
  RUSTSEC-2026-0346), rustls-webpki (RUSTSEC-2026-0382), webpki-roots
  (RUSTSEC-2026-0381), and url (RUSTSEC-2026-0592).

## [0.1.0] — 2026-08-04

Promotes 0.1.0-rc.1. Everything under that release's Added list ships
here unchanged, plus:

### Fixed

- `runs list` and the `runs show` header now render only the commit
  subject line. The API returns the full multi-line commit message, and
  a Dependabot-style body previously spilled out of the table as raw
  lines after the row. `--format json` still carries the complete
  message.

## [0.1.0-rc.1] — 2026-08-04

### Added

- `tfrm login [HOST]` / `tfrm logout [HOST]` — browser OAuth (PKCE S256)
  with a paste fallback for headless sessions; tokens stored in
  terraform's own `~/.terraform.d/credentials.tfrc.json` (mode 0600,
  foreign hosts preserved), so credentials flow both ways with the
  terraform CLI without depending on it.
- `tfrm workspace list|select|current` — org workspace listing with
  current-run status, VCS repo, and latest-change-at; `select` verifies
  the name against the API before persisting to `.tfrm/local.toml`;
  `current` reports the resolved workspace and its source.
- `tfrm runs list` — recent runs with commit SHA (single-request
  include), source column, and a `>` marker on confirmable runs;
  `--status` and `--limit` filters.
- `tfrm runs show <RUN>` — full plan rendering from plan JSON: change
  summary, grouped resource changes, before→after attributes,
  replace-forcing marks, `(sensitive)` and `(known after apply)`
  redaction; degrades to summary counts with a warning when the token
  has write but not admin.
- `tfrm runs diff <A> [B]` — plan-pair diff by resource address with
  `--against latest-applied`, `--all`, `--exit-code`, and
  cross-workspace refusal. Sensitive attributes are compared in-process
  and never rendered: equal means omitted, different means
  `(sensitive — differs)`.
- `tfrm runs apply|discard|cancel` — confirmable-gated apply with a
  type-the-workspace-name prompt, apply-time plan summary, policy-check
  handling (`--override-policy` for soft-mandatory), log streaming, and
  `-m/--comment` on all three actions.
- `--format json` on the four read commands with a documented, pinned
  schema (`docs/cli.md`); progress moves to stderr under JSON.
- Terraform-compatible credential resolution: `--token` flag,
  `TF_TOKEN_<host>` env (terraform's exact host mangling), CLI config
  file and `credentials.tfrc.json`, with `credentials_helper` named in
  the error when configured but unsupported.
