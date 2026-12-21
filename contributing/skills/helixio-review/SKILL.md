---
name: helixio-review
description: Review a Helixio change for correctness, quantitative evidence, compatibility and readiness for submission.
---

# Review a contribution

Read the requested diff, its tests and CONTRIBUTING.md. Review without
editing unless asked. Apply the same standards regardless of authorship.

1. Identify affected callers, unrelated edits and hidden changes to defaults,
   dates, units, signs or tolerances. Check scalar-generic pricing and relevant
   risk axes. Use helixio-validate for independent calculations.
2. Check Rust visibility, Python bindings, exports, stubs, errors, paired
   examples and user documentation. For performance claims compare equivalent
   workloads and builds. Inspect license notices and fixture provenance.
3. Run relevant checks when available. Distinguish reproduced results from
   reported results, skips and failures. Keep confidential inputs out of
   reports. Never assume permission to publish or merge.
4. Lead with concrete findings ordered by impact. Give file and line, observed
   behavior, expected behavior and the smallest next check. End with remaining
   uncertainty and a concise list of commands run.

For example, if a synthetic risk PR only shows matching twins, request a
central difference with units. If its regression fails, give the failing test
and isolate the first divergent input. If the data source is undocumented,
request redistribution evidence or a synthetic replacement. Keep all three
findings open until verified.
