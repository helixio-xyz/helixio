"""The FpML reader: a confirmation-view trade document into an instrument,
with the cashflows the document itself states kept beside it.

A document is something the caller hands in, so one the reader cannot take —
malformed, missing an element, stating a value outside its vocabulary — is
refused as a ``ValueError`` naming the element, like any other input, and
never as a ``HelixError``: no layer of the engine has run. That holds for
``read``, for ``read_all`` and for ``Book.from_fpml(strict=True)`` alike; the
batch forms otherwise hand the same refusals back as rows.

Re-exports from the native extension and defines nothing: a behaviour defined
here would be a behaviour with no Rust twin.
"""

from helixio._core import (
    FpmlBook,
    FpmlTrade,
    ReferenceKind,
    StatedCashflow,
    fpml_complete as complete,
    fpml_read as read,
    fpml_read_all as read_all,
)

__all__ = [
    "FpmlBook",
    "FpmlTrade",
    "ReferenceKind",
    "StatedCashflow",
    "complete",
    "read",
    "read_all",
]
