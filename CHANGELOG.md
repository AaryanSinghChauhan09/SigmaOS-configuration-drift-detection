# Changelog

## Unreleased

### Added

- Add persistent store and CLI over the component model (2026-12-06, `a869916`)

### Fixed

- mutex poison recovery via into_inner (2026-12-08, `ab72579`)
- duration_since(UNIX_EPOCH).unwrap() -> unwrap_or_default (pre-epoch clock safety) (2026-12-08, `856a23f`)

### Changed

- configuration-drift-detection: real sha256sum-based integrity manifests (2026-12-07, `ddf9d65`)
- Update wiki: Standardize format with AAA pattern, principles, architecture (2026-11-22, `754b327`)
