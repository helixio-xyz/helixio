"""The pytest fixtures: the SOFR curve, market and swap book the binding tests
share, built once through the package under test. The values and helpers they
are built from live in `support.py`; the source readers live in `source_seam.py`."""

import datetime

import pytest

import helixio as hlx

from support import IDX, PILLARS, REFERENCE


@pytest.fixture(scope="session")
def curve() -> hlx.curves.DiscountCurve:
    return hlx.curves.DiscountCurve(REFERENCE, PILLARS)


@pytest.fixture(scope="session")
def market(curve) -> hlx.MarketContext:
    return hlx.MarketContext(REFERENCE).with_discount("USD", curve).with_projection(IDX, curve)


@pytest.fixture(scope="session")
def book() -> hlx.Book:
    swap = hlx.products.vanilla_swap(
        "USD", REFERENCE, datetime.date(2031, 1, 1), fixed_rate=0.0320, index=IDX, notional=10_000_000.0, side="receiver"
    )
    return hlx.Book().add("RATES-001", swap, 1.0)


@pytest.fixture(autouse=True)
def _no_default_source():
    """Every test starts and ends with no process default data source: a
    market copies the default when it is built, so one left set would reach
    every market built after it."""
    hlx.set_data_source(None)
    yield
    hlx.set_data_source(None)
