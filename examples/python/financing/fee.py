"""A standalone fee: one known amount on one date, in six steps.

What it is
    A fee is a single known payment: an arrangement fee on a loan, an upfront
    on an off-market swap, a break cost, a premium. Desks book it as a trade
    of its own so it sits in the book beside what it pays for, is discounted
    like any other cash, and drops out once it has settled. Its sign says
    which side of it the holder is on: negative paid, positive received.

Convention
    A fee is discounted from its payment date on the curve of its currency's
    collateral, here EUR cash discounted on the euro short-term rate (€STR)
    OIS curve. It accrues nothing and fixes on nothing; once its payment date
    is before the valuation date it has been paid and is worth nothing. Its
    only market risk is the discount factor to its date.

What it shows
    1. the EUR curve;
    2. a fee paid and the same fee received are mirrors;
    3. by hand: the amount times the discount factor, and its one row;
    4. a fee already paid is worth nothing;
    5. an upfront fee that settles an off-market swap to zero;
    6. a fee's rate risk: amount x discount factor x time, per basis point.

Market
    `EUR_CLOSE` and `EUR_ESTR_PRINTS` from the shared `market` module. The
    fee amounts and dates and the swap's terms are made-up data for
    illustration, not a market record.

Run (from examples/python)
    python -m financing.fee
    cargo run -p helixio-examples --example financing-fee
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, EUR_ESTR_PRINTS, MARKET_DATE

# Made-up data for illustration, not a market record. An arrangement fee of
# 180,000 EUR due on 15 January; one settled in September; a seven-year €STR
# swap on 40 million struck at 2.75%, off the market.
AMOUNT, PAYMENT = 180_000.0, dt.date(2027, 1, 15)
SETTLED = dt.date(2026, 9, 15)
SWAP_NOTIONAL, SWAP_RATE = 40_000_000.0, 0.0275

# --- 1. Mark the EUR curve -------------------------------------------------------
# A EUR fee discounts on €STR OIS, the curve for EUR cash collateralised in EUR.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(EUR_ESTR_PRINTS)
    .with_recipe_quotes("EUR", EUR_CLOSE)
)
print("market:", market.contents()[:3])

# --- 2. Paid and received ------------------------------------------------------------
# The same fee from the payer's side and from the receiver's: equal and
# opposite, each worth a little less than its face because it is paid later.
paid = hlx.products.fee("EUR", PAYMENT, amount=-AMOUNT)
received = hlx.products.fee("EUR", PAYMENT, amount=AMOUNT)
print(f"paid {paid.npv(market):,.2f}  received {received.npv(market):,.2f}")
assert paid.npv(market) == -received.npv(market)
assert 0.0 < received.npv(market) < AMOUNT

# --- 3. By hand ---------------------------------------------------------------------
# The fee's value is its amount times the €STR discount factor to its date,
# and its cashflow table is one row whose present value is that value.
df = market.discount_factor("EUR", PAYMENT)
table = paid.cashflow_records(market)
print(table)
rows = table.to_dict()
print(f"discount factor {df:.10f}; by hand {-AMOUNT * df:,.2f}")
assert abs(paid.npv(market) - (-AMOUNT * df)) < 1e-9
assert rows["kind"] == ["Fee"] and rows["pv"][0] == paid.npv(market)

# --- 4. A fee already paid ------------------------------------------------------------
# A fee paid in September has left the book's future: it is worth nothing and
# its table is empty.
settled = hlx.products.fee("EUR", SETTLED, amount=-AMOUNT)
print(f"settled {settled.npv(market):.2f}, rows {len(settled.cashflow_records(market).to_dict()['kind'])}")
assert settled.npv(market) == 0.0
assert settled.cashflow_records(market).to_dict()["kind"] == []

# --- 5. An upfront that settles an off-market swap --------------------------------------
# A client wants to receive 2.75% fixed for seven years, above the market's
# par rate, so the swap is worth something to it on day one. The dealer
# charges that value as an upfront fee paid on the swap's start date: the
# amount is the swap's value grown to that date. Swap and fee together are
# worth nothing, as a fairly struck trade is.
swap = (
    hlx.templates.get("EUR-ESTR-OIS")
    .swap(MARKET_DATE)
    .with_maturity("7Y")
    .with_notional(SWAP_NOTIONAL)
    .with_fixed_rate(SWAP_RATE)
    .build()
)
start = dict(swap.contract_dates())["effective"]
upfront = hlx.products.fee("EUR", start, amount=-swap.npv(market) / market.discount_factor("EUR", start))
package = hlx.Book().add("ESTR-7Y", swap, 1.0).add("UPFRONT", upfront, 1.0)
package.attach_market(market)
print(f"swap {swap.npv(market):,.2f}  upfront {upfront.npv(market):,.2f}  together {package.npv():.6f}")
assert swap.npv(market) > 0.0
assert abs(package.npv()) < 1e-6

# --- 6. A fee's rate risk -----------------------------------------------------------------
# A fee's value moves only through its discount factor. Moving the EUR zero
# curve up one basis point moves the value by about amount x discount factor
# x the time to payment (Act/365) x 0.0001; for a fee paid, rates up shrink
# the liability, so the move is a gain.
book = hlx.Book().add("FEE", paid, 1.0)
book.attach_market(market)
bumped = book.under(hlx.Scenario("+1bp").shift("discount(EUR)", 0.0001)).npv() - book.npv()
by_hand = AMOUNT * df * (PAYMENT - MARKET_DATE).days / 365.0 * 0.0001
print(f"+1bp on the EUR zero curve: {bumped:.6f}, by hand {by_hand:.6f}")
assert bumped > 0.0
assert abs(bumped - by_hand) < 1e-3 * by_hand
