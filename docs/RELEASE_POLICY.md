# Release Policy (Mandatory)

This policy is mandatory for every NotepadRS release. Do not push a `v*` tag unless every requirement below is satisfied.

## 1. Categorized release notes are required

Every release MUST have a committed release-notes file at `.github/release-notes/vX.Y.Z.md` on `main` before the tag is pushed. The file MUST:

- be non-empty and begin with `# NotepadRS vX.Y.Z`;
- contain these exact level-2 headings, in this order:
  - `## Features`
  - `## Bug Fixes`
  - `## Breaking Changes and Notices`
- contain detailed, user-facing, concrete bullet points — not just a version header or a comparison link;
- use `###` subheadings inside `## Features` where useful (for example Performance, Platform, Editing, Documentation and tooling);
- document new features, bug fixes, breaking changes, MSRV/toolchain changes, platform limitations, behavior changes and known issues;
- never use a comparison-link-only body or the auto-generated `**Full Changelog**: ...` footer/style. GitHub's automatic release-note generation MUST remain disabled.

The release workflow runs `scripts/validate-release-notes.sh` before publishing and fails when the file is missing, lacks a required heading, or contains the banned auto-generated footer. `release-notes.yml` runs the same validation before syncing an existing release.

## 2. Version bump

Update all version locations together:

- `Cargo.toml` — package `version`;
- `Cargo.lock` — the `notepadrs` package version (refresh with `cargo check --release --lib`);
- `packaging/windows/notepadrs.iss` — `AppVersion`.

Use a commit message matching the existing history: `chore: bump version to X.Y.Z`.

## 3. Release checklist

1. Run `cargo fmt --all -- --check`.
2. Run `cargo clippy --all-targets --release -- -D warnings`.
3. Run `cargo test --release`.
4. Create `.github/release-notes/vX.Y.Z.md` from `.github/release-notes/TEMPLATE.md`.
5. Bump all version files and verify `cargo check --release --lib`.
6. Commit the notes/version changes.
7. Create an annotated tag: `git tag -a vX.Y.Z -m "Release vX.Y.Z"`.
8. Push `main` and the tag to `origin`.
9. Verify the published GitHub Release body contains the three categorized sections and no comparison-only footer.

## 4. Editing published release notes

- Edit `.github/release-notes/vX.Y.Z.md` on `main` and push; `.github/workflows/release-notes.yml` updates the matching existing GitHub Release body.
- Editing the body in the GitHub web UI is not the source of truth and will be overwritten the next time the notes file changes.
