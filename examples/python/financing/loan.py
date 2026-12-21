"""A term loan, fixed and floating, amortising, credit-risky and callable, in eight steps.

What it is
    A loan is the oldest financing product there is: the lender pays the
    principal out today (the drawdown), and the borrower pays interest each
    period and the principal back (the servicing). A bank's loan book values
    each loan as a fixed-income asset: its fair rate on today's curve, its
    sensitivity to rates, the borrower's credit, and the options the contract
    grants, above all the borrower's right to prepay when rates fall.

Convention
    A bilateral term loan states its own schedule: here five annual periods
    from spot, 4 November, interest on Act/360. A fixed loan pays a stated
    rate; a floating loan pays an index (SOFR compounded over the period) plus
    a margin. Principal is repaid at maturity (bullet) or in instalments
    (straight-line amortisation, a fifth a year here). Tagged to its borrower,
    the servicing is weighted by the borrower's survival, with recovery on the
    principal outstanding at a default; the drawdown, paid today, is not. A
    callable (prepayable) or puttable loan is priced on a Hull-White short-rate
    lattice.

What it shows
    1. the rates curve;
    2. a fixed loan: lender and borrower, and the par rate;
    3. the rows behind the value, interest by hand;
    4. straight-line amortisation;
    5. a SOFR loan, whose par margin is nil on one curve;
    6. the borrower's credit: worth less, a higher fair rate;
    7. the borrower's prepayment right and the lender's put;
    8. the right to prepay is worth more the more rates can move.

Limitations
    `CallableMoneyMarket` is partial in this release: a floating loan's basis to its
    index is deterministic on the lattice, and there is no OAS quote on a
    credit-tagged or undrawn loan.

Market
    `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared `market` module.
    The loan terms, the borrower's hazard and recovery, and the Hull-White
    parameters are made-up data for illustration, not a market record; the
    borrower is fictional.

Run (from examples/python)
    python -m financing.loan
    cargo run -p helixio-examples --example financing-loan
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

# Made-up data for illustration, not a market record. A five-year loan of 25
# million to a fictional manufacturer, Larkspur Industries, at 5.25% fixed or
# SOFR + 175bp; Larkspur on a flat 2.5% hazard with 40% recovery; prepayment
# or put at par on each anniversary; Hull-White mean reversion 3%, vol 1%.
NOTIONAL, RATE, MARGIN = 25_000_000.0, 0.0525, 0.0175
LARKSPUR = "LARKSPUR/SeniorUnSec/XR14/USD"
HAZARD, RECOVERY = 0.025, 0.40
MEAN_REVERSION, SIGMA = 0.03, 0.01
DATES = [dt.date(2026 + i, 11, 4) for i in range(6)]


def fixed(rate, direction=hlx.products.MoneyMarketDirection.Lend, **terms):
    """The five-year fixed loan at `rate`, Act/360: the lender's side unless told otherwise."""
    return hlx.products.money_market(
        schedule, "USD", kind=hlx.products.MoneyMarketKind.Loan, direction=direction, notional=NOTIONAL, rate=rate, day_count=hlx.dates.DayCountFraction.Act360, **terms
    )


def floating(margin):
    """The lender's side of the five-year SOFR loan at `margin` over."""
    return hlx.products.money_market(
        schedule, "USD", kind=hlx.products.MoneyMarketKind.Loan, direction=hlx.products.MoneyMarketDirection.Lend, notional=NOTIONAL, index="USD-SOFR", spread=margin, day_count=hlx.dates.DayCountFraction.Act360
    )


# --- 1. Mark the rates curve ---------------------------------------------------
# A USD loan discounts, and its floating version projects, on SOFR OIS.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
)
print("rates:", market.contents()[:2])

# --- 2. A fixed loan ----------------------------------------------------------------
# Lend 25 million for five years at 5.25%, well above the swap curve: the
# lender's position is worth more than nothing, the borrower's (the same loan
# booked from its side) exactly the opposite. The par rate is the rate at
# which the loan is worth nothing on this curve; restruck there, it is.
schedule = hlx.dates.Schedule.from_dates(DATES)
loan = fixed(RATE)
par = loan.par_rate(market)
borrowed = fixed(RATE, direction=hlx.products.MoneyMarketDirection.Borrow)
print(f"lender {loan.npv(market):,.2f}  borrower {borrowed.npv(market):,.2f}  par rate {par:.6%}")
assert borrowed.npv(market) == -loan.npv(market)
assert (loan.npv(market) > 0.0) == (RATE > par)
assert abs(fixed(par).npv(market)) < 1e-6

# --- 3. The rows behind the value --------------------------------------------------
# The drawdown paid on 4 November, five interest rows, and the principal
# received back. Each interest row is notional x rate x its Act/360 fraction;
# the rows' present values add up to the loan's value.
table = loan.cashflow_records(market)
print(table)
rows = table.to_dict()
for kind, start, end, amount in zip(rows["kind"], rows["accrual_start"], rows["accrual_end"], rows["amount"]):
    if kind == "Fixed":
        assert abs(amount - NOTIONAL * RATE * (end - start).days / 360.0) < 1e-6
assert abs(sum(rows["pv"]) - loan.npv(market)) < 1e-6

# --- 4. Straight-line amortisation -------------------------------------------------------
# The principal falls by a fifth each year and each year's interest accrues on
# what is still outstanding. At the same above-market rate, less principal
# outstanding earns less excess interest: worth less to the lender, but still
# worth more than nothing.
amortising = fixed(RATE, amortisation="Straight-Line")
amortising_rows = amortising.cashflow_records(market).to_dict()
outstanding = [n for kind, n in zip(amortising_rows["kind"], amortising_rows["notional"]) if kind == "Fixed"]
print("outstanding:", [f"{n:,.0f}" for n in outstanding], f"value {amortising.npv(market):,.2f}")
assert outstanding == [NOTIONAL * (5 - i) / 5 for i in range(5)]
assert 0.0 < amortising.npv(market) < loan.npv(market)

# --- 5. A SOFR loan -----------------------------------------------------------------------
# Floating at SOFR + 175bp. The par margin is the margin at which it is worth
# nothing: projected and discounted on the same SOFR curve, the index leg alone
# reprices the principal to par, so the par margin is nil, and every basis
# point of margin is the lender's profit.
floater = floating(MARGIN)
par_margin = floater.par_spread(market)
print(f"SOFR + 175bp: lender {floater.npv(market):,.2f}, par margin {par_margin * 1e4:.4f}bp")
assert abs(par_margin) < 1e-6
assert floater.npv(market) > 0.0 and abs(floating(par_margin).npv(market)) < 1e-6

# --- 6. The borrower's credit ---------------------------------------------------------------
# Tagged to Larkspur, the interest and principal are weighted by its survival,
# with 40% of the principal outstanding recovered on a default, while the
# drawdown the lender pays today is certain. The loan is worth less to the
# lender, and its fair rate rises by about the borrower's credit spread.
risky = market.with_credit_curve(LARKSPUR, hlx.curves.SurvivalCurve.flat_hazard(MARKET_DATE, HAZARD), RECOVERY)
tagged = hlx.products.credit_linked_money_market(loan, LARKSPUR)
print(f"tagged to {LARKSPUR}: {tagged.npv(risky):,.2f}, fair rate {tagged.par_rate(risky):.6%}")
assert tagged.npv(risky) < loan.npv(risky)
assert tagged.par_rate(risky) > loan.par_rate(risky)
assert abs((tagged.par_rate(risky) - par) - HAZARD * (1.0 - RECOVERY)) < 0.0025

# --- 7. Prepayment and the lender's put ---------------------------------------------------------
# On a Hull-White lattice the loan is valued backwards, period by period. A
# borrower who may repay at par on each anniversary (a call) will do so when
# rates have fallen enough to refinance cheaper: the right is the borrower's,
# so it costs the lender. A lender who may demand repayment at par (a put)
# will when rates have risen: that right is worth having. Without either
# right the lattice gives back the plain loan.
lattice = market.with_hull_white("USD", MEAN_REVERSION, SIGMA)
rights = DATES[1:-1]
prepayable = hlx.products.callable_money_market(loan, [{"date": day, "price": 100.0, "kind": "call"} for day in rights])
puttable = hlx.products.callable_money_market(loan, [{"date": day, "price": 100.0, "kind": "put"} for day in rights])
bullet = loan.npv(lattice)
print(f"bullet {bullet:,.2f}  prepayable {prepayable.npv(lattice):,.2f}  puttable {puttable.npv(lattice):,.2f}")
assert bullet == loan.npv(market)
assert prepayable.npv(lattice) < bullet < puttable.npv(lattice)

# --- 8. The option grows with volatility -----------------------------------------------------------
# The more rates can move, the more likely they move far enough to make the
# borrower prepay: doubling the short-rate vol makes the prepayment right
# worth more, the prepayable loan worth less to the lender.
wild = market.with_hull_white("USD", MEAN_REVERSION, 2.0 * SIGMA)
print(f"prepayable at {SIGMA:.0%} vol {prepayable.npv(lattice):,.2f}, at {2 * SIGMA:.0%} {prepayable.npv(wild):,.2f}")
assert prepayable.npv(wild) < prepayable.npv(lattice)
