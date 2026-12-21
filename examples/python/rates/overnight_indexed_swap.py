"""A USD SOFR overnight indexed swap at the 2 November 2026 close, in six steps.

What it is
    An overnight indexed swap (OIS) exchanges a fixed rate for the daily
    overnight rate compounded over each period. With SOFR it is the benchmark
    USD swap: the curve is quoted in it, collateral earns it, and every other
    USD trade is discounted off the curve it builds.

Convention
    USD SOFR OIS (the `USD-SOFR-OIS` template): spot is two New York business
    days after the trade date; both legs pay annually, two business days after
    each period ends (the payment lag that gives time to compound the last
    print); the fixed leg accrues Act/360; the floating coupon is the daily
    SOFR prints compounded over the period, each published the next business
    morning.

What it shows
    1. one statement from the USD close and the published prints to a market;
    2. a fresh swap from spot reprices its own quote, and the payer mirrors
       the receiver;
    3. a seasoned swap needs every print since its start, and no other;
    4. the cashflows: paid after the period ends, and summing to the value;
    5. risk by quoted tenor: the ladder sums to the par DV01 and matches a
       1bp move in the quotes;
    6. a hedge from the ladder flattens the bucket it sits in.

Market
    `USD_SOFR_CLOSE` (made-up par closes) and `USD_SOFR_PRINTS` (synthetic)
    from the shared `market` module.

Run (from examples/python)
    python -m rates.overnight_indexed_swap
    cargo run -p helixio-examples --example rates-overnight_indexed_swap
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

SOFR = USD_SOFR_CLOSE["USD-SOFR-OIS"]

# --- 1. Mark the curve ---------------------------------------------------------
# A SOFR OIS both projects SOFR and is the instrument collateralised USD cash
# is discounted at, so one curve does both jobs: the USD recipe solves it so
# that every swap on the sheet prices to par. The prints are history the
# floating legs of seasoned trades have already accrued.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
)
print("market holds:", [e for e in market.contents() if e[0] != "fixing"], "+", len(USD_SOFR_PRINTS), "prints")
assert ("discount", "USD") in market.contents()

# --- 2. A fresh swap from spot ------------------------------------------------
# A 10Y swap from spot is the 10Y quote itself, so its par rate is the quote.
# Struck off market, receiving 4.10% when par is lower is worth something, and
# paying it is worth exactly the opposite: the same two legs, the other way
# round.
sofr = hlx.templates.get("USD-SOFR-OIS")
ten_year = sofr.swap(MARKET_DATE).with_maturity("10Y").with_notional(1e6)
fresh = ten_year.at_par(market)
par = fresh.par_rate(market)
receive = ten_year.with_fixed_rate(0.0410).with_side(hlx.products.Side.Receiver).build().npv(market)
pay = ten_year.with_fixed_rate(0.0410).with_side(hlx.products.Side.Payer).build().npv(market)
print(f"10Y par {par:.5%} (sheet {SOFR['10Y']:.5%}); receive 4.10%: {receive:,.2f}, pay: {pay:,.2f}")
assert abs(par - SOFR["10Y"]) < 1e-10
assert abs(fresh.npv(market)) < 1e-9
assert receive > 0.0 and pay == -receive

# --- 3. A seasoned swap needs every print since its start ---------------------
# Traded Thursday 15 October, so spot is Monday 19 October. Its first floating
# coupon compounds every SOFR print from that day to the period's end; the ten
# published up to Friday 30 October are fact, the rest are projected. The
# valuation asks for exactly those ten: not 2 November's own print, which is
# published only tomorrow morning.
seasoned = (
    sofr.swap(dt.date(2026, 10, 15))
    .with_maturity("10Y")
    .with_notional(80e6)
    .with_fixed_rate(0.0381)
    .with_side(hlx.products.Side.Payer)
    .build()
)
dates = dict(seasoned.contract_dates())
needed = seasoned.fixings_needed(MARKET_DATE)
print(f"seasoned: {dates['effective']} to {dates['termination']}, needs {len(needed)} prints")
assert dates["effective"] == dt.date(2026, 10, 19)
assert needed == [(index, day) for index, day, _ in USD_SOFR_PRINTS]

# --- 4. The cashflows ---------------------------------------------------------
# One row per annual coupon on each leg. Each pays two business days after its
# accrual period ends, the lag that lets the last print be compounded before
# the cash moves. A fixed coupon is notional x rate x Act/360 fraction; the
# rows' present values add up to the swap's value.
table = seasoned.cashflow_records(market)
print(table)
flows = table.to_dict()
for kind, rate, tau, amount, end, paid in zip(
    flows["kind"], flows["rate"], flows["year_fraction"], flows["amount"], flows["accrual_end"], flows["payment_date"]
):
    assert paid > end, "paid after the period it accrues over"
    if kind == "Fixed":
        assert abs(amount - 80e6 * rate * tau) < 1e-6
assert abs(sum(flows["pv"]) - seasoned.npv(market)) < 1e-6

# --- 5. Risk by the tenors the desk quotes ------------------------------------
# The par ladder moves each quote on the sheet by 1bp in turn, re-solves the
# curve, and reprices: the risk a trader hedges with the swaps they can trade.
# A swap with ten years left loads almost all of it on the 10Y quote. Nothing
# past 10Y carries risk, since no cashflow reaches past it. The ladder adds up
# to the par DV01, which is what moving every quote 1bp together gives, to
# first order.
book = hlx.Book().add("SOFR-10Y-PAY", seasoned, 1.0)
book.attach_market(market)
report = book.report([hlx.risk.rates.PAR_DV01, hlx.risk.rates.PAR_LADDER])
print(report)
rows = report.to_dict()
ladder = {label: v for m, label, v in zip(rows["measure"], rows["label"], rows["value"]) if m == "PAR_LADDER"}
par_dv01 = next(v for m, v in zip(rows["measure"], rows["value"]) if m == "PAR_DV01")
moved = book.under(hlx.Scenario("+1bp").shift("rate_quotes(discount(USD))", 0.0001)).npv() - book.npv()
print(f"PAR_DV01 {par_dv01:,.2f}; every quote +1bp {moved:,.2f}")
assert list(ladder) == list(SOFR), "one row per quoted tenor"
assert abs(sum(ladder.values()) - par_dv01) < 1e-6 * abs(par_dv01)
assert all(ladder[t] == 0.0 for t in ("15Y", "20Y", "30Y")), "no risk past the last cashflow"
assert max(ladder, key=lambda t: abs(ladder[t])) == "10Y"
assert abs(moved - par_dv01) < 0.01 * abs(par_dv01)

# --- 6. A hedge from the ladder -----------------------------------------------
# To flatten the 10Y bucket the desk receives fixed on a fresh 10Y par swap,
# sized by the ratio of the two trades' 10Y risk. Risk is linear in quantity,
# so the hedged book carries none on the 10Y quote; what remains is the small
# curve risk from the seasoned swap's dates sitting two weeks off spot.
unit = hlx.Book().add("unit", fresh, 1.0)
unit.attach_market(market)
unit_rows = unit.report([hlx.risk.rates.PAR_LADDER]).to_dict()
per_unit = dict(zip(unit_rows["label"], unit_rows["value"]))["10Y"]
hedged = hlx.Book().add("SOFR-10Y-PAY", seasoned, 1.0).add("HEDGE-10Y", fresh, -ladder["10Y"] / per_unit)
hedged.attach_market(market)
after = hedged.report([hlx.risk.rates.PAR_LADDER]).to_dict()
residual = dict(zip(after["label"], after["value"]))
print(f"hedge: {-ladder['10Y'] / per_unit:,.1f} x 1mm 10Y par swaps; 10Y bucket after {residual['10Y']:,.6f}")
assert abs(residual["10Y"]) < 1e-6 * abs(ladder["10Y"])
assert abs(hedged.npv() - book.npv()) < 1e-6, "a par hedge costs nothing"
