"""Typed calls from raw option quotes to price probabilities."""

import datetime
from typing import assert_type

import helixio as hlx


def probabilities(expiry: datetime.datetime, now: datetime.datetime) -> None:
    ready = hlx.vols.prepare_option_chain(
        expiry, now, strikes=[90.0, 100.0, 100.0], kinds=["put", "put", hlx.products.OptionKind.Call],
        bids=[1.0, 4.0, None], asks=[1.1, 4.1, None], lasts=[None, None, 5.0],
        weighting=hlx.vols.QuoteWeighting.Spread, max_age=datetime.timedelta(days=1),
    )
    assert_type(ready, hlx.vols.PreparedOptionChain)
    assert_type(ready.implied_forward, hlx.vols.ImpliedForward | None)
    assert_type(hlx.vols.implied_forward([100.0], [5.0], [4.0]).forward, float)
    fit = hlx.vols.calibrate_listed_vols("SYN", [ready.chain], quote="USD", butterfly_free=True)
    distribution = fit.svi.distribution(expiry)
    assert_type(distribution, hlx.vols.PriceDistribution)
    assert_type(distribution.quantile(0.5), float)
    assert_type(distribution.moments(), hlx.vols.PriceMoments)
    assert_type(fit.svi.vol_records([90.0], [expiry]), hlx.Records)
    assert_type(fit.svi.quantile_records([0.1, 0.9]), hlx.Records)
