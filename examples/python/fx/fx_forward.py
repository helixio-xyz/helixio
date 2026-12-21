"""An outright EUR/USD forward at the 2 November 2026 close, in seven steps.

What it is
    An FX forward is one exchange of two currencies on an agreed future date
    (the value date) at a rate agreed today (the contract rate, or outright).
    A corporate hedging a euro receivable buys dollars forward; a fund hedging
    a dollar asset sells them. Nothing changes hands until the value date.

Convention
    EUR/USD is quoted as dollars per one euro: EUR is the base currency, USD
    the quote (or terms) currency. A spot trade settles two business days
    after the trade date (T+2) on the joint TARGET and New York calendars, so
    the quoted spot rate is the price of euros delivered on the spot date, not
    today. A forward's price is quoted as the spot plus forward points
    (pips, 1e-4 of a dollar per euro), and the points follow from the two
    currencies' interest rates by covered interest parity: whoever holds the
    higher-yielding currency until the value date must give that carry back in
    the rate. Each leg discounts on its own currency's overnight curve (cash
    collateral in that currency), and the trade values in the quote currency.

What it shows
    1. one statement from the two rate sheets and the spot to a market;
    2. the spot settles on its spot date, and today's rate is the spot carried
       back through both curves;
    3. the outright forward by covered interest parity, and its points;
    4. an off-market forward is worth its rate difference to the forward,
       discounted; struck at the forward it is worth nothing, and the seller
       holds the buyer's value with the sign turned;
    5. FX delta and DV01 in one report, and a spot move against the delta,
       exactly, because a forward is linear in the spot;
    6. a cross through USD: GBP/EUR has no quote of its own, so the market
       triangulates it from GBP/USD and EUR/USD;
    7. a forward whose value date has passed has exchanged, and is worth
       nothing.

Market
    `USD_SOFR_CLOSE`, `EUR_CLOSE`, `GBP_CLOSE` (made-up par closes) and
    `FX_SPOTS` (made-up spots) from the shared `market` module. The trade
    terms are made up for illustration.

Run (from examples/python)
    python -m fx.fx_forward
    cargo run -p helixio-examples --example fx-fx_forward
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, FX_SPOTS, GBP_CLOSE, MARKET_DATE, USD_SOFR_CLOSE

# Made-up trade terms for illustration: buy 25 million euros for value on
# Tuesday 4 May 2027 (six months after spot) at 1.1580 dollars per euro.
NOTIONAL = 25_000_000.0
VALUE_DATE = dt.date(2027, 5, 4)
CONTRACT_RATE = 1.1580
SPOT = next(rate for base, quote, rate in FX_SPOTS if (base, quote) == ("EUR", "USD"))

# --- 1. Mark the market --------------------------------------------------------
# An FX forward reads three things: the spot, and one discount curve per
# currency. Each recipe turns its overnight-swap sheet into the curve that
# discounts cash collateralised in that currency (SOFR for USD, €STR for EUR,
# SONIA for GBP). The spots go in as quoted, units of quote per one base.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_recipe_quotes("EUR", EUR_CLOSE)
    .with_recipe_quotes("GBP", GBP_CLOSE)
    .with_fx_rates(FX_SPOTS)
)
print("market holds:", [key for role, key in market.contents() if role in ("discount", "fx")])

# --- 2. Spot settles on the spot date ------------------------------------------
# The 1.1437 on the screen buys euros delivered on the spot date, two TARGET and
# New York business days after Monday 2 November: Wednesday 4 November. The
# rate for an exchange today (the "today rate" a valuation starts from) is
# that spot carried back two days through both curves: S_0 = S_spot x
# P_USD(spot) / P_EUR(spot). With dollar rates above euro rates, today's rate is
# about a pip below the spot.
settles = market.fx_settlement("EUR", "USD")
today = market.fx_rate_today("EUR", "USD")
p_usd_spot = market.discount_factor("USD", settles)
p_eur_spot = market.discount_factor("EUR", settles)
print(f"spot {SPOT} settles {settles}; today's rate {today:.8f}")
assert settles == dt.date(2026, 11, 4), "T+2 on TARGET and New York"
assert abs(today - SPOT * p_usd_spot / p_eur_spot) < 1e-12

# --- 3. The outright by covered interest parity --------------------------------
# A dealer can deliver euros on the value date two ways: buy them forward, or
# buy them today, deposit them in euros and fund the dollars in dollars. Both
# must cost the same, so F = S_0 x P_EUR(T) / P_USD(T). The forward points are
# F - S_spot in pips. Dollars yield more than euros here, so euros trade at a
# forward premium (positive points): the euro holder is paid for the carry
# they give up.
p_usd = market.discount_factor("USD", VALUE_DATE)
p_eur = market.discount_factor("EUR", VALUE_DATE)
forward = today * p_eur / p_usd
points = (forward - SPOT) * 1e4
print(f"6M outright {forward:.6f} = spot {SPOT} + {points:.2f} points")
assert (forward > SPOT) == (p_eur > p_usd), "the lower-yielding currency trades at a premium"

# --- 4. Value an off-market forward --------------------------------------------
# Long 25 million euros at 1.1580: on the value date the desk receives the
# euros and pays 1.1580 dollars each. Marked against the market forward, it is
# worth (F - K) x N dollars on the value date, discounted on the dollar curve.
# The contract rate is above the forward, so the buyer is under water. Struck at
# the forward the trade is worth nothing (that is what "the forward" means),
# and the counterparty, short the same euros, holds the value with the sign
# turned.
bought = hlx.products.fx_forward(
    "EUR", "USD", base_amount=NOTIONAL, contract_rate=CONTRACT_RATE, value_date=VALUE_DATE
)
sold = hlx.products.fx_forward(
    "EUR", "USD", base_amount=-NOTIONAL, contract_rate=CONTRACT_RATE, value_date=VALUE_DATE
)
at_forward = hlx.products.fx_forward(
    "EUR", "USD", base_amount=NOTIONAL, contract_rate=forward, value_date=VALUE_DATE
)
npv = bought.npv(market)
by_parity = (forward - CONTRACT_RATE) * NOTIONAL * p_usd
print(f"long EUR 25m at {CONTRACT_RATE}: {npv:,.2f} USD (by parity {by_parity:,.2f})")
assert abs(npv - by_parity) < 1e-6 * NOTIONAL
assert abs(at_forward.npv(market)) < 1e-6 * NOTIONAL, "struck at the forward, worth nothing"
assert abs(sold.npv(market) + npv) < 1e-9 * NOTIONAL, "the seller holds minus the buyer"

# --- 5. FX delta and a spot move -----------------------------------------------
# FX delta is the dollar P&L per unit move in EUR/USD: for a forward, the euro
# notional discounted from the value date back to spot on the euro curve,
# expressed in dollars. DV01 is what one basis point on the curves makes. A
# forward is linear in the spot, so a 1% move in EUR/USD makes exactly
# delta x spot x 1%: there is no gamma to explain.
book = hlx.Book().add("EURUSD-6M-FWD", bought, 1.0)
book.attach_market(market)
report = book.report([hlx.risk.NPV, hlx.risk.fx.FX_DELTA, hlx.risk.rates.DV01])
print(report)
rows = report.to_dict()
delta = next(v for m, v in zip(rows["measure"], rows["value"]) if m == "FX_DELTA")
up = book.under(hlx.Scenario("EUR/USD +1%").shift("fx(EUR/USD)", 0.01))
pnl = up.npv() - book.npv()
print(f"EUR/USD +1%: P&L {pnl:,.2f} against delta x spot x 1% = {delta * SPOT * 0.01:,.2f}")
assert 0.0 < delta < NOTIONAL, "long euros: positive delta, less than the undiscounted notional"
assert abs(pnl - delta * SPOT * 0.01) <= 1e-6 * abs(pnl), "linear in the spot"

# --- 6. A cross through USD ----------------------------------------------------
# GBP/EUR is quoted on no screen in this market; dealers make it out of the
# two dollar pairs, GBP/USD divided by EUR/USD. The market triangulates it the
# same way, so a sterling-euro forward values with no rate of its own: its
# outright is the GBP/USD forward over the EUR/USD forward, and it values in
# its quote currency, euros, on the euro curve.
cross = hlx.products.fx_forward(
    "GBP", "EUR", base_amount=10_000_000.0, contract_rate=1.1420, value_date=VALUE_DATE
)
p_gbp = market.discount_factor("GBP", VALUE_DATE)
gbpusd = market.fx_rate_today("GBP", "USD") * p_gbp / p_usd
cross_forward = gbpusd / forward
cross_npv = cross.npv(market)
print(f"GBP/EUR 6M outright {cross_forward:.6f}; long GBP 10m at 1.1420: {cross_npv:,.2f} EUR")
assert abs(cross_npv - (cross_forward - 1.1420) * 10_000_000.0 * p_eur) < 1e-6 * 10_000_000.0

# --- 7. A forward that has settled ---------------------------------------------
# A forward struck in August for value on Friday 30 October exchanged its
# currencies last week. What it made or lost is cash now, not a mark, so the
# trade itself is worth nothing at this close.
settled = hlx.products.fx_forward(
    "EUR", "USD", base_amount=NOTIONAL, contract_rate=1.1690, value_date=dt.date(2026, 10, 30)
)
print(f"settled 30 October: {settled.npv(market):.2f}")
assert settled.npv(market) == 0.0
