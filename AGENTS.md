# Agent guide for Helixio

Start with [CONTRIBUTING.md](CONTRIBUTING.md) for the pinned Rust toolchain,
uv environment, maturin build, focused tests and full CI commands. The same
review rules apply to autonomous, assisted and human work. Human ownership
and AI disclosure are optional.

## Choose a workflow

Read the tracked guides directly in a fresh clone. With Python 3.12+ at the
root, run `python contributing/skills/manage.py render` to enable the shortcuts, then
`python contributing/skills/manage.py check`. Edit tracked sources and render again.

| Guide | Codex | Claude Code |
|---|---|---|
| [Develop and test](contributing/skills/helixio-dev/SKILL.md) | `$helixio-dev` | `/helixio-dev` |
| [Implement a product](contributing/skills/helixio-add-product/SKILL.md) | `$helixio-add-product` | `/helixio-add-product` |
| [Validate numerical results](contributing/skills/helixio-validate/SKILL.md) | `$helixio-validate` | `/helixio-validate` |
| [Review changes](contributing/skills/helixio-review/SKILL.md) | `$helixio-review` | `/helixio-review` |

User skills for pricing, market data and AI workflows live in the separate `helixio-ai` repository.

## Working agreements

- Keep contract validation and scalar-generic pricing in crates/helixrs.
  Use decimal rates, spreads and volatilities. State signs, dates and units.
- Keep PyO3 bindings, exports and stubs aligned in crates/helixio. Rebuild
  the extension after Rust edits before testing Python.
- Put the changelog entry in a new file under changelog.d. Add a new stub,
  round-trip row or typed client as a new file, and names to shared lists one
  per line, as “Add to a shared list” in CONTRIBUTING.md says. Write no counts.
- Verify numerical changes independently. Keep Python and Rust examples
  synchronized and update affected docs. Report commands, failures and skips.
- Use synthetic reproductions. Verify data rights and attribution before
  adding fixtures. Route sensitive reports through [SECURITY.md](SECURITY.md).
- Follow the [PR template](.github/PULL_REQUEST_TEMPLATE.md). Maintainers tag
  and publish releases. Leave both to them.
