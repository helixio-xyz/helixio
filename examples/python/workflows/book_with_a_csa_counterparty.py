"""Book a USD swap facing a counterparty whose CSA posts EUR collateral.

What it is
    A collateralised trade is discounted at the rate its collateral earns.
    When a counterparty's credit support annex (CSA) has it post EUR cash
    against a USD trade, the USD cash flows are funded through EUR collateral,
    so they discount on a USD curve built through the FX swap and cross
    currency basis markets: USD collateralised in EUR. The trade terms are the
    same as against any other counterparty; who it faces changes its value.

Convention
    USD SOFR OIS terms. A counterparty master names each counterparty's CSA by
    the overnight index of the collateral it posts (EUR cash earns €STR). The
    USD-under-EUR curve is read off EUR under USD, the one curve the EUR/USD
    collateral market is solved as, from EUR/USD FX swaps quoted as outrights
    in USD per EUR and €STR/SOFR cross-currency basis swaps, on top of the
    SOFR and €STR curves and the EUR/USD spot.

What it shows
    1. one market: the SOFR and EUR closes, the spot, and the cross sheet that
       builds the USD-under-EUR curve;
    2. the counterparty master on the market, and a counterparty looked up;
    3. the same draft booked under the default USD CSA and facing the
       counterparty: the second discounts on USD-CSA-EUR;
    4. the projection is the same, the discounting is not: the values
       differ, and each trade's rows add up to its own value;
    5. struck at par facing the counterparty, the trade is worth nothing, at
       a par rate a fraction of a basis point from the USD CSA's;
    6. payer and receiver mirror each other under the same CSA.

Market
    `USD_SOFR_CLOSE`, `EUR_CLOSE` and `FX_SPOTS` (made-up closes) from the
    shared `market` module. The FX swap and basis quotes, the counterparty
    master and the trade terms below are made up for illustration, not a
    market record.

Run (from examples/python)
    python -m workflows.book_with_a_csa_counterparty
    cargo run -p helixio-examples --example workflows-book_with_a_csa_counterparty
"""

import helixio as hlx
from market import EUR_CLOSE, FX_SPOTS, MARKET_DATE, PARTIES, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: EUR/USD FX swaps as
# outrights in USD per EUR, and €STR/SOFR basis spreads on the EUR leg.
CROSS = {
    "EUR-USD-FXSWAP": {"3M": 1.14800, "6M": 1.15195, "1Y": 1.15932},
    "EUR-USD-ESTR-SOFR-BASIS": {"2Y": -0.0011, "5Y": -0.0014, "10Y": -0.0013},
}
# Made-up counterparty master: Example Counterparty Bank, under the acronym
# EXCPTY, posts EUR cash.
ACRONYM = "EXCPTY"
# Made-up trade terms: receive 3.70% for four years on 35 million.
NOTIONAL, FIXED_RATE = 35_000_000.0, 0.0370

# --- 1. Mark the market --------------------------------------------------------
# The USD and EUR recipes build their own collateral curves first; the spot
# links the two currencies; the cross sheet then builds the curve USD cash
# flows discount on when the collateral is EUR. The order matters: the
# cross-currency curve is solved on the curves already marked.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_recipe_quotes("EUR", EUR_CLOSE)
    .with_fx_rates(FX_SPOTS)
    .with_recipe_quotes("USD-CSA-EUR", CROSS)
)
for role, key in market.contents():
    print(f"  {role:<11} {key}")

# --- 2. The counterparty master ---------------------------------------------------
# Who posts what lives in the counterparty master, not on the trade: put it on
# the market once, and every trade booked facing a counterparty reads its CSA
# from there. A counterparty the master does not hold is simply absent.
market = market.with_counterparties([hlx.Counterparty(ACRONYM, "EUR-ESTR")])
counterparty = market.try_counterparty(ACRONYM)
print(f"{ACRONYM} ({PARTIES[1]}) is in the master: {counterparty is not None}")
assert counterparty is not None and market.try_counterparty("NOBODY") is None

# --- 3. One draft, two counterparties ----------------------------------------------
# The draft holds the economic terms. Built as it stands it takes the
# template's default, a USD CSA, discounting on SOFR; built facing the
# counterparty it discounts on the USD-under-EUR curve.
draft = hlx.templates.get("USD-SOFR-OIS").swap(MARKET_DATE).with_maturity("4Y").with_notional(NOTIONAL).with_fixed_rate(FIXED_RATE)
usd_csa = draft.build()
facing = draft.with_counterparty(counterparty).build()
usd_needs, facing_needs = dict(usd_csa.market_data_needs()), dict(facing.market_data_needs())
print(f"USD CSA discounts on {usd_needs['discount']}; facing {ACRONYM} on {facing_needs['discount']}")
assert usd_needs["discount"] == "USD" and facing_needs["discount"] == "USD-CSA-EUR"
assert usd_needs["projection"] == facing_needs["projection"], "SOFR is projected off the same curve"

# --- 4. What the CSA changes ---------------------------------------------------
# Same coupons, same projected SOFR, different discount factors: the two
# values differ by the funding the collateral implies. Each trade's rows
# still add up to its own value.
usd_value, facing_value = usd_csa.npv(market), facing.npv(market)
print(f"npv under a USD CSA {usd_value:,.2f}; facing {ACRONYM} {facing_value:,.2f}")
assert usd_value != facing_value
for trade in (usd_csa, facing):
    assert abs(sum(trade.cashflow_records(market).to_dict()["pv"]) - trade.npv(market)) < 1e-6

# --- 5. Struck at par facing the counterparty ----------------------------------------
# The fair rate is struck on the curve the trade discounts on, so a trade
# struck at par facing the counterparty is worth nothing there. Its par rate
# sits a fraction of a basis point from the USD CSA's: the projection fixes
# the floating leg, and the discounting only reweights the periods.
fair = draft.with_counterparty(counterparty).at_par(market)
fair_rate, usd_rate = fair.par_rate(market), usd_csa.par_rate(market)
print(f"par facing {ACRONYM} {fair_rate:.6%}; par under a USD CSA {usd_rate:.6%}")
assert abs(fair.npv(market)) < 1e-6
assert fair_rate != usd_rate and abs(fair_rate - usd_rate) < 1e-4

# --- 6. Payer and receiver ---------------------------------------------------------
# The other side of the same trade, facing the same counterparty, is the
# same value with the sign turned.
payer = draft.with_side(hlx.products.Side.Payer).with_counterparty(counterparty).build()
print(f"receiver {facing_value:,.2f}; payer {payer.npv(market):,.2f}")
assert abs(payer.npv(market) + facing_value) < 1e-6
