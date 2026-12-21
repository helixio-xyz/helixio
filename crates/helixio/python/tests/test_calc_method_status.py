"""The vendor calc methods' convention status, from Python.

The convention status is listed and published —
`bonds.yield_convention_status()` is Rust's registry as a table, every code with
its status, the pending ones naming what they await.
"""

import helixio as hlx


def test_every_code_reports_its_status():
    table = hlx.bonds.yield_convention_status()
    rows = table.to_dict()
    assert len(rows["code"]) == 119
    assert set(rows["status"]) == {"pinned", "pending"}
    pending = [c for c, s in zip(rows["code"], rows["status"]) if s == "pending"]
    assert len(pending) == 57
    for status, note in zip(rows["status"], rows["outstanding"]):
        assert (status == "pending") == bool(note)
    assert rows["code"] == sorted(rows["code"])
