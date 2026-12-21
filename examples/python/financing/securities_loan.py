"""A securities loan: a bond lent for a fee, against securities or cash, in seven steps.

What it is
    In a securities loan the owner of a bond hands it to a borrower for a
    while and is paid a lending fee for it. The borrower usually needs that
    very bond: to deliver into a short sale, to cover a failed settlement, or
    to make a futures delivery. The lender (a pension fund, an insurer, a
    dealer's inventory desk) keeps the bond's economics, since coupons are
    passed back, and earns the fee on top. The borrower posts collateral for
    the term: other securities, or cash on which the lender pays interest at
    an agreed "rebate" rate.

Convention
    The fee is a simple annual rate on the bond's dirty market value, accrued
    each day on the template's day count (Act/360 for USD) and paid at the end
    of the loan, or on each interim interest date when the loan pays monthly.
    Each day's value is the bond's forward dirty price on its financing (repo)
    curve. Against securities the collateral changes hands and comes back, so
    the loan is worth its fee. Against cash the loan is also a repo: the
    lender of the bond is the borrower of the cash, at the rebate. A rebate
    below the general-collateral (GC) repo rate is how a cash loan charges for
    a bond in demand.

What it shows
    1. the rates curve;
    2. the GC repo curve, fitted to term repo rates;
    3. a bond lent for a fee: lender and borrower;
    4. the fee rebuilt by hand, day by day;
    5. the fee paid monthly, worth more for being paid sooner;
    6. a loan against cash: the repo at the rebate plus the fee;
    7. rate and repo risk, against securities and against cash.

Limitations
    The fee accrues on the bond's forward value on the curves, not on a daily
    re-marked screen price; the loan has a far date (no open loan); a loan is
    classic and in one currency.

Market
    `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared `market` module.
    The term repo rates, the bond, the fee, the rebate and the loan's terms
    are made-up data for illustration, not a market record.

Run (from examples/python)
    python -m financing.securities_loan
    cargo run -p helixio-examples --example financing-securities_loan
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

# Made-up data for illustration, not a market record. USD GC term repo rates,
# simple Act/360 from today; the bond lent, a 4% note maturing February 2034,
# booked at a dirty price of 101.50; a lending fee of 40bp a year; a rebate of
# 3% on cash collateral; and the two month-ends of a loan that pays monthly.
GC_TERM_RATES = [
    (dt.date(2026, 11, 3), 0.0393),
    (dt.date(2026, 12, 2), 0.0389),
    (dt.date(2027, 2, 2), 0.0381),
    (dt.date(2027, 5, 3), 0.0372),
]
NOMINAL, PRICE = 20_000_000.0, 101.50
FEE, REBATE = 0.0040, 0.0300
THREE_MONTHS = dt.date(2027, 2, 2)
MONTHLY = [dt.date(2026, 12, 2), dt.date(2027, 1, 4)]
ONE_DAY = dt.date(2026, 11, 3) - MARKET_DATE

# --- 1. Mark the rates curve ---------------------------------------------------
# The fee is discounted on the SOFR OIS curve, and the repo curve the bond is
# financed on is marked as a spread over it.
rates = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
)
print("rates:", rates.contents()[:2])

# --- 2. The GC repo curve ---------------------------------------------------------
# The desk quotes GC as simple rates for terms from today, and the spread curve
# is fitted to give them back exactly. A securities loan reads this curve
# twice: to carry the bond's value forward day by day, and, against cash, to
# value the cash leg.
gc = hlx.curves.RepoSpreadCurve.from_term_rates(rates.curve("discount(USD)"), GC_TERM_RATES)
market = rates.with_repo_spread("USGC", gc, "discount(USD)")
for day, rate in GC_TERM_RATES:
    tau = (day - MARKET_DATE).days / 360.0
    print(f"  GC to {day}: {rate:.4%}, spread over SOFR {gc.spread(day) * 1e4:+.2f}bp")
    assert abs(market.repo_discount("USGC", day) - 1.0 / (1.0 + rate * tau)) < 1e-14

# --- 3. Lend the bond for a fee ---------------------------------------------------
# Three months on the USD GC template: 20 million of the note lent at 40bp a
# year, against other securities. The collateral comes back as it went, so the
# loan is worth its fee: positive to the lender, who earns it, and exactly the
# opposite to the borrower, who pays it.
gc_repo = hlx.templates.get("USD-GC-REPO")
bond = hlx.products.fixed_rate_bond(
    "USD", dt.date(2024, 2, 15), dt.date(2034, 2, 15), coupon=0.04, frequency=hlx.dates.Frequency.SemiAnnual, day_count=hlx.dates.DayCountFraction.ActActIcma
)


def loan(side=hlx.products.LoanSide.Lend, **terms):
    """A three-month loan of the note on the GC template, financed on GC."""
    return gc_repo.securities_loan(
        MARKET_DATE, "3M", side=side, security=bond, price=PRICE, face=NOMINAL, fee=FEE, repo_key="USGC", **terms
    )


lent, borrowed = loan(), loan(hlx.products.LoanSide.Borrow)
print(f"{lent.product()}: lender {lent.npv(market):,.2f}, borrower {borrowed.npv(market):,.2f}")
print(f"dates {dict(lent.contract_dates())}")
assert lent.product() == hlx.products.ProductKind.SecuritiesLoan
assert loan(fee_valuation=hlx.products.FundingValuation.Accrual).npv(market) == 0.0
assert loan(fee_discounting=hlx.products.FundingDiscounting.Repo).npv(market) > 0.0
assert lent.npv(market) > 0.0 and borrowed.npv(market) == -lent.npv(market)
assert dict(lent.contract_dates())["end"] == THREE_MONTHS

# --- 4. The fee rebuilt by hand ---------------------------------------------------
# Each day of the loan earns fee x 1/360 on the bond's dirty value that day:
# its value today on the SOFR curve, carried forward at the GC repo rate. The
# days add up to one payment at the end, discounted back on the SOFR curve.
# The value grows through the term (it accrues coupon faster than it costs to
# finance), so the fee is a little more than the rule of thumb of fee x value
# today x days/360.
days = [MARKET_DATE + n * ONE_DAY for n in range((THREE_MONTHS - MARKET_DATE).days)]
values = [hlx.bonds.forward_price(bond, market, day, hlx.bonds.PriceBasis.Dirty, repo_key="USGC") for day in days]
df = market.discount_factor("USD", THREE_MONTHS)
by_hand = FEE * NOMINAL / 100.0 * sum(value / 360.0 for value in values) * df
thumb = FEE * NOMINAL * values[0] / 100.0 * len(days) / 360.0 * df
print(f"{len(days)} days; dirty value {values[0]:.6f} today, {values[-1]:.6f} on the last day; df {df:.8f}")
print(f"fee by hand {by_hand:,.4f}, the loan {lent.npv(market):,.4f}, rule of thumb {thumb:,.2f}")
assert abs(by_hand - lent.npv(market)) < 1e-6
assert thumb < by_hand < 1.01 * thumb

# --- 5. A fee paid monthly --------------------------------------------------------
# Most loans bill the fee each month. Stated as interest dates, each period's
# accrual is paid at its own end rather than held to February: the same fee,
# received sooner, so it is worth slightly more to the lender. One payment's
# worth of money moves about a month or two earlier, which is small.
monthly = loan(interest_dates=MONTHLY)
rows = monthly.cashflow_records(market).to_dict()
assert rows["kind"] == ["Fee"] * (len(MONTHLY) + 1)
assert abs(sum(rows["pv"]) - monthly.npv(market)) < 1e-6
sooner = monthly.npv(market) - lent.npv(market)
print(f"paid monthly {monthly.npv(market):,.2f}, at the end {lent.npv(market):,.2f}, sooner is worth {sooner:,.2f}")
assert 0.0 < sooner < 0.01 * lent.npv(market)

# --- 6. A loan against cash -------------------------------------------------------
# Against cash the borrower of the bond hands over 20.3 million and is paid
# the rebate on it. To the lender of the bond that is a repo: cash borrowed
# against the note at 3%, when the market charges 3.81% for three months. So
# the loan against cash is worth the repo at the rebate plus the fee, and the
# cheap cash is worth more than the fee itself: a low rebate is the usual way
# to charge for a bond in demand.
against_cash = loan(rebate=REBATE)
repo = gc_repo.repo(
    MARKET_DATE, "3M", side=hlx.products.RepoSide.Repo, collateral=bond, price=PRICE, rate=REBATE, face=NOMINAL, repo_key="USGC"
)
print(
    f"against cash {against_cash.npv(market):,.2f} = repo at the rebate {repo.npv(market):,.2f} "
    f"+ fee {lent.npv(market):,.2f}"
)
assert abs(against_cash.npv(market) - (repo.npv(market) + lent.npv(market))) < 1e-6
assert repo.npv(market) > lent.npv(market)
assert loan(hlx.products.LoanSide.Borrow, rebate=REBATE).npv(market) == -against_cash.npv(market)

# --- 7. Risk ----------------------------------------------------------------------
# Against securities the lender holds only a fee on the bond's value: higher
# rates lower that value and the fee with it (a small negative DV01), and a
# higher repo rate carries the value forward faster (a tiny positive REPO01).
# Against cash the lender has borrowed 20.3 million at a fixed rate, so a 1bp
# rise in the repo rate is worth about cash x days/360 x 1bp, discounted.
risks = []
for name, trade in (("against securities", lent), ("against cash", against_cash)):
    book = hlx.Book().add("LOAN", trade, 1.0)
    book.attach_market(market)
    report = book.report([hlx.risk.rates.DV01, hlx.risk.rates.REPO01])
    dv01 = report.where(measure="DV01").one("value")
    repo01 = report.where(measure="REPO01").one("value")
    print(f"{name}: DV01 {dv01:,.2f}, REPO01 {repo01:,.2f}")
    risks.append((dv01, repo01))
cash_01 = NOMINAL * PRICE / 100.0 * len(days) / 360.0 * 1e-4 * df
print(f"cash x days/360 x 1bp x df = {cash_01:,.2f}")
assert risks[0][0] < 0.0 < risks[0][1]
assert abs(risks[0][1]) < 0.01 * risks[1][1]
assert abs(risks[1][1] - cash_01) < 0.02 * cash_01

# --- 8. Cross a coupon date with noncash collateral ---
crossing = gc_repo.securities_loan(
    MARKET_DATE, "4M", side=hlx.products.LoanSide.Lend, security=bond, price=PRICE, face=NOMINAL, fee=FEE, repo_key="USGC"
)
rows = crossing.cashflow_records(market).to_dict()
assert rows["kind"] == ["ManufacturedCoupon", "Fee"]
coupon = rows["amount"][0]
assert abs(coupon - NOMINAL * 0.02) < 1e-6
fee_pv = rows["pv"][1]
assert abs(fee_pv - crossing.npv(market)) < 1e-6
print(f"manufactured coupon {coupon:.2f}, fee PV {fee_pv:.2f}")
