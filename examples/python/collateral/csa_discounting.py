"""A CSA named by the currency it posts, and what it does to a USD swap, in four steps.

What it is
    A collateralised swap is discounted at the rate its collateral earns. A
    credit support annex (CSA) says what collateral a trade posts: a USD swap
    whose CSA posts USD cash discounts on the SOFR curve; the same swap under a
    CSA posting EUR cash discounts on the curve for USD flows funded by EUR
    collateral, keyed USD-CSA-EUR. The draft carries that choice in one field.

Convention
    A discount key is `{currency}` for the currency's own collateral and
    `{currency}-CSA-{collateral}` otherwise. The projection of SOFR does not
    depend on the CSA: only the discounting does. A collateral choice can be
    stated three ways (by the currency the CSA posts, by a counterparty whose
    CSA it is, or by the key itself), and whichever is stated last decides.

What it shows
    1. the draft names the key it will discount under, and only when it is
       not the family default;
    2. three ways to state the CSA give one trade, worth the same;
    3. a market without the curve names the key it lacks;
    4. struck at par under either CSA the trade is worth nothing, and an
       off-par trade is its par spread on each CSA's own annuity.

Market
    `USD_SOFR_CLOSE` (made-up par closes) from the shared `market` module. The
    USD-under-EUR curve is the SOFR curve under a flat zero spread; the spread
    and the trade terms are made up for illustration, not a market record.

Run (from examples/python)
    python -m collateral.csa_discounting
    cargo run -p helixio-examples --example collateral-csa_discounting
"""

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: USD flows funded by EUR
# collateral discount 12bp below SOFR, and the desk receives 4.20% on a 10Y.
CROSS_SPREAD = -0.0012
NOTIONAL, FIXED = 25e6, 0.0420

# --- 1. The CSA, named by the currency it posts ----------------------------------
# A USD draft under a USD CSA discounts on the USD curve, the family default,
# so its description says nothing about collateral. Under a EUR or GBP CSA it
# discounts on the USD-under-EUR or USD-under-GBP curve, and says so.
sofr = hlx.templates.get("USD-SOFR-OIS")
draft = sofr.swap(MARKET_DATE).with_maturity("10Y").with_notional(NOTIONAL).with_fixed_rate(FIXED)
for ccy in ["USD", "EUR", "GBP"]:
    print(repr(draft.with_csa(ccy)))
assert "under" not in repr(draft.with_csa("USD")), "the own-currency CSA is the default"
assert "under USD-CSA-EUR" in repr(draft.with_csa("EUR"))
assert "under USD-CSA-GBP" in repr(draft.with_csa("GBP"))

# --- 2. Three verbs, one field ---------------------------------------------------
# The market marks the SOFR curve from the close and pins the USD-under-EUR
# curve beside it. The same trade by a CSA's currency, by a counterparty whose
# CSA posts EUR (named by its overnight index, €STR), or by the key itself is
# one trade, worth one value; the own-currency trade reads the other curve. The
# cross curve's discount factors are higher (its rates are lower), so a
# receiver struck above par is worth more under the EUR CSA.
own = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_CLOSE)
cross = own.curve("discount(USD)").with_zero_spread(CROSS_SPREAD, hlx.dates.DayCountFraction.Act365Fixed)
market = own.with_discount("USD", cross, collateral="EUR")
counterparty = hlx.Counterparty("EXCB-EUR", "EUR-ESTR")  # Example Counterparty Bank, EUR CSA
by_csa = draft.with_csa("EUR").build()
by_counterparty = draft.with_counterparty(counterparty).build()
by_key = draft.with_discount_key("USD-CSA-EUR").build()
plain = draft.build()
for name, trade in [("csa", by_csa), ("counterparty", by_counterparty), ("key", by_key), ("own currency", plain)]:
    print(f"  by {name:<13} npv {trade.npv(market):>14,.2f}")
assert by_csa.npv(market) == by_counterparty.npv(market) == by_key.npv(market)
assert by_csa.npv(market) > plain.npv(market) > 0, "higher discount factors, more value above par"
assert "under" not in repr(draft.with_counterparty(counterparty).with_csa("USD")), "the last stated wins"
assert "under USD-CSA-EUR" in repr(draft.with_csa("USD").with_counterparty(counterparty))

# --- 3. A market without the curve names the key it lacks --------------------------
# A GBP-CSA trade needs USD-CSA-GBP, which this market does not hold. It refuses
# rather than falling back to the SOFR curve, and the refusal names the key, so
# the desk knows exactly which curve to mark.
try:
    draft.with_csa("GBP").build().npv(market)
except hlx.MissingMarketInputError as refused:
    print("\n", refused)
    assert "USD-CSA-GBP" in str(refused)
else:
    raise AssertionError("a GBP-CSA trade must refuse a market with no USD-under-GBP curve")

# --- 4. Struck at par under a CSA ----------------------------------------------------
# The par rate is the projected SOFR leg over the fixed annuity, both discounted
# on the CSA's curve. The projection is the same under either CSA and the
# discounting moves both legs together, so the fair rate moves only through
# the weighting of the forwards: a fraction of a basis point. What the CSA
# moves is the value of an off-par trade, which is its par spread times the
# annuity on that CSA's own curve.
under_eur = sofr.swap(MARKET_DATE).with_maturity("10Y").with_csa("EUR").at_par(market)
own_ccy = sofr.swap(MARKET_DATE).with_maturity("10Y").at_par(market)
print(f"\npar under EUR CSA {under_eur.par_rate(market):.5%}   own currency {own_ccy.par_rate(market):.5%}")
assert abs(under_eur.npv(market)) < 1e-6 and abs(own_ccy.npv(market)) < 1e-6, "par is worth nothing"
assert abs(under_eur.par_rate(market) - own_ccy.par_rate(market)) < 1e-4, "within a basis point"
for trade in (by_csa, plain):
    rows = trade.cashflow_records(market).to_dict()
    annuity = sum(pv for kind, pv in zip(rows["kind"], rows["pv"]) if kind == "Fixed") / FIXED
    assert abs(trade.npv(market) - (FIXED - trade.par_rate(market)) * annuity) < 1e-3, "par spread on the annuity"
