"""A counterparty's CSA decides which curve discounts a trade, in four steps.

What it is
    A desk books against a counterparty, and the credit support annex (CSA)
    signed with that counterparty says what collateral its trades post. The
    collateral earns its own overnight rate, so it decides the discount curve:
    a USD swap facing a counterparty under a EUR CSA discounts on the
    USD-under-EUR curve; the same swap under a USD CSA, or booked with no
    counterparty at all, on the SOFR curve.

Convention
    A counterparty is an acronym and a CSA, the CSA named by the overnight
    index its collateral earns (€STR for EUR cash, SOFR for USD cash). A trade
    discounts under `{currency}` when the CSA posts its own currency and under
    `{currency}-CSA-{collateral}` otherwise. A counterparty master is reference
    data the market carries, looked up by acronym.

What it shows
    1. what pricing reads off a counterparty: the key a trade discounts under;
    2. one draft facing three counterparties, each naming its key;
    3. a market without the cross curve refuses by key; with it, each trade is
       valued on its own curve and the risk splits by curve;
    4. a master the market carries resolves by acronym, moves no value, and
       the collateral stated last decides.

Market
    `USD_SOFR_CLOSE` (made-up par closes) and `PARTIES` (fictional) from the
    shared `market` module. The USD-under-EUR curve is the SOFR curve under a
    flat zero spread; the spread and the trade terms are made up for
    illustration, not a market record.

Run (from examples/python)
    python -m collateral.counterparty_csa
    cargo run -p helixio-examples --example collateral-counterparty_csa
"""

import helixio as hlx
from market import MARKET_DATE, PARTIES, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: USD flows funded by EUR
# collateral discount 20bp below SOFR; every trade receives 4.00% on 7Y.
CROSS_SPREAD = -0.0020
NOTIONAL, FIXED = 40e6, 0.0400

# --- 1. Who the desk faces ---------------------------------------------------------
# Example Counterparty Bank has signed two annexes with the house, booked as two
# acronyms: one posting EUR cash (earning €STR), one posting USD cash (earning
# SOFR). The only thing pricing reads off a counterparty is the key a trade
# will discount under: the trade's own currency where the CSA posts it, the
# currency under the CSA's otherwise.
house, bank = PARTIES
eur_csa = hlx.Counterparty("EXCB-EUR", "EUR-ESTR")
usd_csa = hlx.Counterparty("EXCB-USD", "USD-SOFR")
print(f"{house} faces {bank} under two annexes:")
for cp in (eur_csa, usd_csa):
    print(f"  {cp} posts {cp.collateral_currency()}, so a USD trade discounts on {cp.collateral_for('USD')}")
assert eur_csa.collateral_for("USD") == "USD-CSA-EUR" and eur_csa.collateral_for("EUR") == "EUR"
assert usd_csa.collateral_for("USD") == "USD"

# --- 2. One draft, three counterparties ------------------------------------------
# The draft carries the key it will discount under and says so where it is not
# the family's own currency. Facing a USD-CSA counterparty is the default a
# USD swap already has, so that draft reads as a plain one, and so does a
# house trade booked with no counterparty.
sofr = hlx.templates.get("USD-SOFR-OIS")
draft = sofr.swap(MARKET_DATE).with_maturity("7Y").with_notional(NOTIONAL).with_fixed_rate(FIXED)
print("\n", repr(draft.with_counterparty(eur_csa)))
assert "under USD-CSA-EUR" in repr(draft.with_counterparty(eur_csa))
assert "under" not in repr(draft.with_counterparty(usd_csa)) and "under" not in repr(draft)
facing_eur = draft.with_counterparty(eur_csa).build()
facing_usd = draft.with_counterparty(usd_csa).build()
house_trade = draft.build()

# --- 3. The market refuses by key, then values each trade on its own curve ---------
# A market holding the SOFR curve alone names the key it lacks and the keys
# the valuation needs; one pin of USD under EUR collateral completes it. The
# cross curve sits below SOFR, its discount factors are higher, so the
# EUR-CSA receiver (struck above par) is worth more. The risk rows split by
# the curve each trade reads: the SOFR curve discounts two trades, the cross
# curve one, and the SOFR projection all three.
own = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_CLOSE)
try:
    facing_eur.npv(own)
except hlx.MissingMarketInputError as refused:
    print("\nwithout the cross curve:", refused)
    assert "USD-CSA-EUR" in str(refused)
else:
    raise AssertionError("a EUR-CSA trade must refuse a market with no USD-under-EUR curve")
cross = own.curve("discount(USD)").with_zero_spread(CROSS_SPREAD, hlx.dates.DayCountFraction.Act365Fixed)
market = own.with_discount("USD", cross, collateral="EUR")
book = (
    hlx.Book()
    .add("EXCB-EUR-7Y", facing_eur, 1.0)
    .add("EXCB-USD-7Y", facing_usd, 1.0)
    .add("HOUSE-7Y", house_trade, 1.0)
)
for trade_id, trade, _ in book.trades():
    print(f"  {trade_id:<13} npv {trade.npv(market):>14,.2f}")
assert facing_usd.npv(market) == house_trade.npv(market), "a USD CSA is the family default"
assert facing_eur.npv(market) > house_trade.npv(market) > 0, "the cross curve's higher factors"
book.attach_market(market)  # the market holds every curve, so nothing is fetched
assert abs(book.npv() - sum(t.npv(market) * q for _, t, q in book.trades())) < 1e-6
risk = book.risk().risk()
curves = sorted({row.split(" ")[0] for row in risk.to_dict()["input"]})
print("risk rows by curve:", curves)
assert curves == ["discount(USD)", "discount(USD-CSA-EUR)", "projection(USD-SOFR)"]

# --- 4. A master the market carries ----------------------------------------------
# A desk resolves counterparties by acronym from a master. The master is
# reference data: attaching it moves no value, and an acronym it does not hold
# is None, not an error, so the caller decides what an unknown name means. A
# trade struck at par facing the resolved counterparty is worth nothing on its
# own curve. The collateral is the last stated, and a CSA named by currency is
# the same field as one named through a counterparty.
held = market.with_counterparties([eur_csa, usd_csa])
facing = held.counterparty("EXCB-EUR")
assert held.try_counterparty("NOBODY") is None
assert book.npv() == sum(t.npv(held) * q for _, t, q in book.trades()), "the master moves no value"
trade = sofr.swap(MARKET_DATE).with_maturity("7Y").with_counterparty(facing).at_par(held)
print(f"\nstruck at par facing {facing.acronym}: {trade.par_rate(held):.4%}, npv {trade.npv(held):.1e}")
assert abs(trade.npv(held)) < 1e-6
assert "under" not in repr(draft.with_counterparty(eur_csa).with_csa("USD"))
assert "under USD-CSA-EUR" in repr(draft.with_csa("USD").with_counterparty(eur_csa))
assert repr(draft.with_csa("EUR")) == repr(draft.with_counterparty(eur_csa))
print("the collateral is the last stated")
