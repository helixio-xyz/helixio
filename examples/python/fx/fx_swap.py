"""A spot-against-one-year EUR/USD FX swap at the 2 November 2026 close.

What it is
    An FX swap is two opposite exchanges of the same pair: a near leg (here on
    the spot date) and a far leg (here one year later). The desk that buys
    euros near and sells them back far has, in effect, lent dollars and
    borrowed euros for a year, fully collateralised by the currencies
    themselves. It is the instrument treasuries and banks fund with: the
    largest FX product by turnover, larger than spot.

Convention
    Quoted in swap points: the far outright less the near, in pips (1e-4
    dollars per euro). The near leg is usually struck at the market and the far
    leg at near plus points, so all the price lives in the points, and the
    points are the interest differential: by covered interest parity they
    carry the gap between dollar and euro rates over the swap's life. "Buy/
    sell" names the near leg first: buy euros near, sell them far. Each leg
    discounts on its own currency's overnight curve.

What it shows
    1. one statement from both rate sheets and the spot to a market;
    2. the near and far outrights and the points between them;
    3. the swap as a loan: the euro rate the points imply is the euro curve's;
    4. an off-market swap is worth the sum of its two forwards;
    5. at the market's two outrights it is worth nothing, and the other side
       holds the value with the sign turned;
    6. its spot risk nearly cancels, and what is left is rate risk.

Market
    `USD_SOFR_CLOSE`, `EUR_CLOSE` (made-up par closes) and `FX_SPOTS` (made-up
    spots) from the shared `market` module. Trade terms are made up for
    illustration.

Run (from examples/python)
    python -m fx.fx_swap
    cargo run -p helixio-examples --example fx-fx_swap
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, FX_SPOTS, MARKET_DATE, USD_SOFR_CLOSE

# Made-up trade terms for illustration: buy/sell 50 million euros, spot against
# Thursday 4 November 2027, the far leg struck at 1.1690.
NOTIONAL = 50_000_000.0
FAR_DATE = dt.date(2027, 11, 4)
FAR_RATE = 1.1690

# --- 1. Mark the market --------------------------------------------------------
# A swap reads what each of its forwards reads: the spot and the two
# currencies' discount curves, each from its overnight-swap recipe.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_recipe_quotes("EUR", EUR_CLOSE)
    .with_fx_rates(FX_SPOTS)
)
today = market.fx_rate_today("EUR", "USD")
near_date = market.fx_settlement("EUR", "USD")
print(f"near leg on the spot date {near_date}, far leg on {FAR_DATE}")


def outright(on: dt.date) -> float:
    """EUR/USD for value `on` by covered interest parity: S_0 x P_EUR / P_USD."""
    return today * market.discount_factor("EUR", on) / market.discount_factor("USD", on)


# --- 2. The swap points --------------------------------------------------------
# The near outright for the spot date is the spot itself: the spot is the
# price for that day. The far outright adds a year of carry, and the points
# are the difference. Dollar rates are above euro rates, so the points are
# positive: euros cost more for later delivery.
near_rate, far_rate = outright(near_date), outright(FAR_DATE)
points = (far_rate - near_rate) * 1e4
print(f"near {near_rate:.6f}  far {far_rate:.6f}  points {points:+.2f}")
spot = next(rate for base, quote, rate in FX_SPOTS if (base, quote) == ("EUR", "USD"))
assert abs(near_rate - spot) < 1e-12, "the near leg on the spot date is the spot"
assert (far_rate > near_rate) == (
    market.discount_factor("EUR", FAR_DATE) > market.discount_factor("USD", FAR_DATE)
), "the points carry the rate differential"

# --- 3. The swap as a loan -----------------------------------------------------
# Buying euros near and selling them far is borrowing euros against dollars.
# A treasurer reads the points as an interest rate: the euro rate implied by
# the swap, given the dollar rate over the same year. Covered interest parity
# makes it the euro curve's own simple rate between the two dates, which is
# why an FX swap desk and a money-market desk quote one market.
tau = (FAR_DATE - near_date).days / 360.0
usd_growth = market.discount_factor("USD", near_date) / market.discount_factor("USD", FAR_DATE)
implied_eur = (usd_growth * near_rate / far_rate - 1.0) / tau
eur_curve = (market.discount_factor("EUR", near_date) / market.discount_factor("EUR", FAR_DATE) - 1.0) / tau
print(f"euro rate the points imply {implied_eur:.5%}, the euro curve's {eur_curve:.5%} (Act/360)")
assert abs(implied_eur - eur_curve) < 1e-12

# --- 4. Value an off-market swap -----------------------------------------------
# Buy 50 million euros near at the market, sell them back far at 1.1690. The
# far rate is above the far outright, so selling there is a gain. A swap is no
# more than its two forwards, and its value is theirs added up.
near = hlx.products.fx_forward(
    "EUR", "USD", base_amount=NOTIONAL, contract_rate=near_rate, value_date=near_date
)
far = hlx.products.fx_forward(
    "EUR", "USD", base_amount=-NOTIONAL, contract_rate=FAR_RATE, value_date=FAR_DATE
)
swap = hlx.products.fx_swap(near, far)
npv = swap.npv(market)
legs = near.npv(market) + far.npv(market)
print(f"buy/sell EUR 50m: {npv:,.2f} USD; its legs {legs:,.2f}")
assert abs(npv - legs) < 1e-6
assert (npv > 0.0) == (FAR_RATE > far_rate), "selling far above the outright gains"

# --- 5. At the market ----------------------------------------------------------
# Struck at both outrights, the swap is worth nothing: that is the price a
# dealer shows. The counterparty's sell/buy, every amount turned, holds the
# value with the sign turned.
at_market = hlx.products.fx_swap(
    near,
    hlx.products.fx_forward(
        "EUR", "USD", base_amount=-NOTIONAL, contract_rate=far_rate, value_date=FAR_DATE
    ),
)
mirror = hlx.products.fx_swap(
    hlx.products.fx_forward(
        "EUR", "USD", base_amount=-NOTIONAL, contract_rate=near_rate, value_date=near_date
    ),
    hlx.products.fx_forward(
        "EUR", "USD", base_amount=NOTIONAL, contract_rate=FAR_RATE, value_date=FAR_DATE
    ),
)
print(f"at the market {at_market.npv(market):.6f}; the sell/buy {mirror.npv(market):,.2f}")
assert abs(at_market.npv(market)) < 1e-6 * NOTIONAL
assert abs(mirror.npv(market) + npv) < 1e-9 * NOTIONAL

# --- 6. Spot risk cancels; rate risk is left -----------------------------------
# The near leg is long euros and the far leg short the same euros, so a move
# in the spot moves both nearly alike: the swap's FX delta is the two legs'
# deltas added, and only the euro discounting between near and far separates
# them. What the swap really carries is the rate differential: DV01, all of it
# in the far leg, since the near leg on the spot date has nothing left to
# discount over.
def spot_delta(trade_id, trade):
    """The trade's FX delta, booked alone on the market: dollars per unit of EUR/USD."""
    book = hlx.Book().add(trade_id, trade, 1.0)
    book.attach_market(market)
    report = book.report([hlx.risk.fx.FX_DELTA, hlx.risk.rates.DV01])
    print(trade_id, report, sep="\n")
    rows = report.to_dict()
    return next(v for m, v in zip(rows["measure"], rows["value"]) if m == "FX_DELTA")


delta_near, delta_far, delta_swap = spot_delta("NEAR", near), spot_delta("FAR", far), spot_delta("SWAP", swap)
assert abs(delta_swap - (delta_near + delta_far)) < 1e-6 * NOTIONAL
assert abs(delta_swap) < 0.1 * abs(delta_near), "the spot risk nearly cancels"
