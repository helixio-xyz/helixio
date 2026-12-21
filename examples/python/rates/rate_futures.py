"""Three-month SOFR futures at the 2 November 2026 close, in seven steps.

What it is
    A listed SOFR future settles on the SOFR compounded over one IMM quarter,
    quoted as a price: 100 minus that rate. Margin moves daily with the price,
    so a position is worth the price change times the contracts times the
    point value. The quarterly strip is the most liquid way to trade where
    the Fed takes SOFR over the next few years, and the USD curve is built
    through it.

Convention
    CME three-month SOFR futures (the `USD-SOFR-3M-FUT` template): the
    reference quarter runs from the third Wednesday of the contract month to
    the third Wednesday three months later; daily SOFR is compounded over it;
    trading stops the business day before the quarter ends; 1bp of price is
    worth $25 a contract. Daily margining makes the futures rate sit above
    the forward rate by a convexity adjustment, which a short-rate model
    supplies.

Limitations
    Exchange trading calendars are not modelled, so the last trading day is
    computed on the SOFR fixing calendar.

What it shows
    1. the USD close read off every segment, three futures among them;
    2. the listed contracts: reference quarter and last trading day;
    3. a contract in its reference quarter needs every print since it began;
    4. the fair price reprices the futures quotes the curve was built from;
    5. a position is worth the price move times contracts and point value;
    6. under Hull-White, convexity lowers the fair price and grows with expiry;
    7. the position's DV01 is the value of a 1bp move in its price.

Market
    `USD_SOFR_LADDER` (made-up deposit, policy-meeting, futures and swap
    closes) and `USD_SOFR_PRINTS` (synthetic) from the
    shared `market` module, plus Hull-White parameters held in this file.

Run (from examples/python)
    python -m rates.rate_futures
    cargo run -p helixio-examples --example rates-rate_futures
"""

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_LADDER, USD_SOFR_PRINTS

# Made-up data for illustration, not a market record: Hull-White mean
# reversion and short-rate volatility for USD, as a calibration to caps or
# swaptions would supply them.
HULL_WHITE = (0.03, 0.008)

FUTURES = USD_SOFR_LADDER["USD-SOFR-3M-FUT"]
LISTED = {"MAR27": (2027, 3), "JUN27": (2027, 6), "SEP27": (2027, 9)}

# --- 1. Mark the curve from every segment --------------------------------------
# The short end is quoted in what trades there: an overnight deposit, an OIS
# over the December policy meeting's window, then the three quarterly futures
# that start after it. Each
# future pins the curve over its reference quarter; swaps take over from two
# years. The recipe reads a future's price as 100 minus its rate.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_LADDER)
)
futures = hlx.templates.get("USD-SOFR-3M-FUT")
print("curves:", [e for e in market.contents() if e[0] != "fixing"])

# --- 2. The listed contracts ---------------------------------------------------
# A contract is named by its month. Its reference quarter starts on that
# month's third Wednesday (the IMM date) and ends on the next IMM date; the
# position's accrual dates are that quarter; trading stops the business day
# before it ends, once all but the last print is known.
for code, (year, month) in LISTED.items():
    start, end = futures.reference_period(year, month)
    last = futures.last_trading_day(year, month)
    position = futures.rate_future_contract(year, month, contracts=1.0, traded_price=96.0)
    print(f"{code}: quarter {start} to {end}, last trades {last}")
    assert start.weekday() == 2 and 15 <= start.day <= 21, "third Wednesday"
    assert dict(position.contract_dates()) == {"accrual_start": start, "accrual_end": end}
    assert start < last < end

# --- 3. A contract in its reference quarter -----------------------------------
# The September contract's quarter began on 16 September, so its settlement
# rate already contains every SOFR print since that day. The valuation asks
# for all of them; the shared market holds prints only from 19 October, so it
# refuses rather than guessing the rest.
september = futures.rate_future_contract(2026, 9, contracts=1.0, traded_price=96.0)
needed = september.fixings_needed(MARKET_DATE)
print(f"SEP26 needs {len(needed)} prints, {needed[0][1]} to {needed[-1][1]}")
assert needed[0][1] == futures.reference_period(2026, 9)[0]
assert needed[-1][1] == USD_SOFR_PRINTS[-1][1], "up to the last published print"
try:
    hlx.rates.futures_price(september, market)
except hlx.MissingMarketInputError as refused:
    print("on this market:", refused)
else:
    raise AssertionError("a contract in its quarter must refuse to price without its prints")

# --- 4. The fair price reprices the strip -------------------------------------
# With no convexity, the fair price is 100 minus the SOFR forward compounded
# over the quarter, read off the curve. The curve was solved through these
# three prices, so it gives each back.
for code, (year, month) in LISTED.items():
    fair = hlx.rates.futures_price(futures.rate_future_contract(year, month, contracts=1.0, traded_price=96.0), market)
    print(f"{code}: fair {fair:.4f}, quoted {FUTURES[code]:.4f}")
    assert abs(fair - FUTURES[code]) < 1e-9

# --- 5. A position's value ----------------------------------------------------
# Twenty MAR27 contracts bought at 96.18 are worth the price gained since,
# times contracts, times the point value. The point value is the contract's,
# not the trade's: every position on every contract earns the same per bp.
# A short is the same position with the other sign.
long = futures.rate_future_contract(2027, 3, contracts=20.0, traded_price=96.18)
short = futures.rate_future_contract(2027, 3, contracts=20.0, traded_price=96.18, position=hlx.products.Position.Short)
other = futures.rate_future_contract(2027, 6, contracts=5.0, traded_price=96.40)
fair_mar, fair_jun = hlx.rates.futures_price(long, market), hlx.rates.futures_price(other, market)
per_bp = long.npv(market) / ((fair_mar - 96.18) * 100 * 20)
print(f"20 MAR27 long from 96.18: {long.npv(market):,.2f}; ${per_bp:.2f} per bp per contract")
assert long.npv(market) > 0.0 and short.npv(market) == -long.npv(market)
assert abs(other.npv(market) / ((fair_jun - 96.40) * 100 * 5) - per_bp) < 1e-9

# --- 6. Convexity under Hull-White --------------------------------------------
# A long future gains margin when rates fall, just as cash is cheaper to fund,
# and loses it when they rise; a forward settles once. That asymmetry makes
# the futures rate exceed the forward rate, by more the further out the
# quarter. Under Hull-White the adjustment reads directly as a rate, and the
# adjusted price is the forward price less 100 times it.
modelled = market.with_hull_white("USD", *HULL_WHITE)
previous = 0.0
for code, (year, month) in [*LISTED.items(), ("DEC27", (2027, 12))]:
    plain = futures.rate_future_contract(year, month, contracts=1.0, traded_price=96.0)
    adjusted = plain.with_hull_white_convexity()
    convexity = hlx.rates.futures_convexity(adjusted, modelled)
    fair, lower = hlx.rates.futures_price(plain, modelled), hlx.rates.futures_price(adjusted, modelled)
    print(f"{code}: convexity {convexity * 1e4:.4f}bp, price {fair:.5f} -> {lower:.5f}")
    assert convexity > previous, "convexity grows with expiry"
    assert abs((fair - lower) - 100 * convexity) < 1e-10
    previous = convexity

# --- 7. Risk ------------------------------------------------------------------
# A long future is short rates: when the curve rises 1bp the forward rises
# about 1bp and the price falls about 0.01. So the DV01 is close to minus the
# value of a 0.01 price move on the position.
book = hlx.Book().add("SFR-MAR27", long, 1.0)
book.attach_market(market)
report = book.report([hlx.risk.rates.DV01])
print(report)
dv01 = report.to_dict()["value"][0]
cheaper = futures.rate_future_contract(2027, 3, contracts=20.0, traded_price=96.17).npv(market)
price_bp = cheaper - long.npv(market)
print(f"DV01 {dv01:,.2f}; a 0.01 price move is worth {price_bp:,.2f}")
assert dv01 < 0.0
assert abs(dv01 + price_bp) < 0.02 * price_bp
