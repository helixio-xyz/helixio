# Unreleased changes

Each pull request adds one file here, so two of them never edit the same lines.
Do not edit `CHANGELOG.md`.

Name the file after the issue, such as `HELI-187-short-name.md`. Without an
issue, use the branch name. Write it as it will read in the changelog, with only
the headings you need:

```markdown
### Added

- `risk.example` gives an example. Wrap long entries and indent them by two
  spaces.

### Changed

- What a caller has to know after upgrading.
```

The headings are `### Added`, `### Changed`, `### Deprecated`, `### Removed`,
`### Fixed` and `### Security`. From the repository root,
`python tools/changelog/changelog.py show` prints every file merged under one
heading each. At a release a maintainer runs
`python tools/changelog/changelog.py release 1.2.3`, which moves the entries into
`CHANGELOG.md` and deletes the files.
