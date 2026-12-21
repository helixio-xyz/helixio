"""A tri-party repo: cash against a basket an agent allocates, in seven steps.

What it is
    In a tri-party repo a custodian bank, the tri-party agent, stands between
    the cash lender and the cash borrower. The two agree only the cash, the
    term, the rate and a collateral schedule: the list of bonds the lender
    will take and the haircut on each kind. The agent then picks bonds from
    the borrower's account to cover the cash, values them every day, tops the
    basket up or releases the surplus, and passes coupons back. Money funds
    lend most of their cash this way, because they want a secured rate
    without choosing or settling the bonds themselves.

Convention
    USD general-collateral repo: same-day start, money-market interest on
    Act/360, repaid with the principal at the far date. The cash is stated
    outright, not derived from one bond's price. Each allocated bond counts
    at its dirty market value less its haircut: a 2% haircut lets 100 of
    value cover 98 of cash. The trade is financed on the schedule's own repo
    curve, here marked as a spread over general collateral (GC), because a
    lender who accepts a wider basket asks a little more than Treasury GC.

What it shows
    1. the rates curve;
    2. the GC repo curve and the schedule's curve over it;
    3. a reverse tri-party repo booked against three bonds;
    4. its cash leg, valued exactly as a plain repo's;
    5. the basket's margin, rebuilt by hand from the haircuts;
    6. the repo side, the mirror of the reverse;
    7. an allocation the product refuses.

Limitations
    Partial in this release: the basket is the allocation the caller states.
    The agent's eligibility tests, concentration limits, daily re-allocation
    and substitutions are not modelled, and the bonds are valued on the
    discount curve, not at screen prices.

Market
    `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared `market` module.
    The term repo rates, the schedule's spread, the three bonds, the
    haircuts and the trade's terms are made-up data for illustration, not a
    market record.

Run (from examples/python)
    python -m financing.tri_party_repo
    cargo run -p helixio-examples --example financing-tri_party_repo
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

# Made-up data for illustration, not a market record. USD GC term repo rates,
# simple Act/360 from today; a collateral schedule, "TRIPARTY-UST", financed
# 3bp over GC; and the basket the agent has allocated: three Treasury-like
# bonds as (issued, maturity, coupon, nominal, haircut). The schedule cuts a
# longer bond more, because its price moves more before a default is cured.
GC_TERM_RATES = [
    (dt.date(2026, 11, 3), 0.0393),
    (dt.date(2026, 12, 2), 0.0389),
    (dt.date(2027, 2, 2), 0.0381),
    (dt.date(2027, 5, 3), 0.0372),
]
SCHEDULE = "TRIPARTY-UST"
SCHEDULE_SPREAD = [(dt.date(2027, 5, 3), 0.0003)]
BASKET = [
    (dt.date(2024, 11, 15), dt.date(2029, 11, 15), 0.0350, 20_000_000.0, 0.01),
    (dt.date(2024, 2, 15), dt.date(2034, 2, 15), 0.0400, 18_000_000.0, 0.02),
    (dt.date(2021, 8, 15), dt.date(2046, 8, 15), 0.0450, 15_000_000.0, 0.05),
]
CASH, RATE = 50_000_000.0, 0.0390
THREE_MONTHS = dt.date(2027, 2, 2)


def accrual(day):
    """Act/360 from the close."""
    return (day - MARKET_DATE).days / 360.0


# --- 1. Mark the rates curve ---------------------------------------------------
# Repo curves are marked as spreads over the SOFR OIS discount curve, the
# overnight secured rate's own curve. The basket's bonds are valued on it too.
rates = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
)
print("rates:", rates.contents()[:2])

# --- 2. The GC curve and the schedule's curve ------------------------------------
# GC is fitted to the desk's term rates and bound under the currency, the key
# every USD repo falls back to. The schedule's curve is bound under the
# schedule's own name as a spread over GC, so it moves with GC and the desk
# marks only the 3bp. A tri-party repo looks for its schedule first.
gc = hlx.curves.RepoSpreadCurve.from_term_rates(rates.curve("discount(USD)"), GC_TERM_RATES)
market = rates.with_repo_spread("USD", gc, "discount(USD)").with_repo_spread(
    SCHEDULE, hlx.curves.RepoSpreadCurve(MARKET_DATE, SCHEDULE_SPREAD), "repo(USD)"
)
schedule_rate = (1.0 / market.repo_discount(SCHEDULE, THREE_MONTHS) - 1.0) / accrual(THREE_MONTHS)
print(f"repo({SCHEDULE}) over {market.repo_base(SCHEDULE)}; 3M GC 3.8100%, schedule {schedule_rate:.4%}")
assert market.repo_base(SCHEDULE) == "repo(USD)"
assert abs(schedule_rate - (0.0381 + 0.0003)) < 1e-12, "spreads add in simple-rate space"

# --- 3. A reverse tri-party repo ---------------------------------------------------
# The desk lends 50 million for three months at 3.90% under the schedule: a
# reverse repo, cash out today and back with interest in February. The agent
# has allocated three bonds, each with its own nominal and haircut. The trade
# names no single bond and no price: the cash is the cash.
gc_repo = hlx.templates.get("USD-GC-REPO")
bonds = [
    hlx.products.fixed_rate_bond(
        "USD", issued, maturity, coupon=coupon, frequency=hlx.dates.Frequency.SemiAnnual, day_count=hlx.dates.DayCountFraction.ActActIcma
    )
    for issued, maturity, coupon, _, _ in BASKET
]
allocation = [(bond, nominal, haircut) for bond, (_, _, _, nominal, haircut) in zip(bonds, BASKET)]
tri = gc_repo.tri_party_repo(
    MARKET_DATE, "3M", side=hlx.products.RepoSide.Reverse, cash=CASH, repo_key=SCHEDULE, allocation=allocation, rate=RATE
)
print(f"{tri.product()} against {len(allocation)} bonds, dates {dict(tri.contract_dates())}")
assert tri.product() == hlx.products.ProductKind.TriPartyRepo
assert dict(tri.contract_dates())["end"] == THREE_MONTHS

# --- 4. The cash leg is a plain repo's ----------------------------------------------
# The value is the cash leg alone: 50 million out, 50 million plus interest
# back, discounted on the schedule's repo curve. A plain repo for the same
# cash, dates and rate, financed on the same key, is worth exactly the same,
# whichever bond stands behind it. Lending at 3.90% when the schedule trades
# at 3.84% is worth about six basis points of a quarter's interest.
plain = gc_repo.repo(
    MARKET_DATE, "3M", side=hlx.products.RepoSide.Reverse, collateral=bonds[0], price=100.0, rate=RATE, cash=CASH, repo_key=SCHEDULE
)
repaid = CASH * (1.0 + RATE * accrual(THREE_MONTHS))
by_hand = repaid * market.repo_discount(SCHEDULE, THREE_MONTHS) - CASH
print(f"tri-party {tri.npv(market):,.2f}, plain repo {plain.npv(market):,.2f}, by hand {by_hand:,.2f}")
assert tri.npv(market) == plain.npv(market)
assert abs(tri.npv(market) - by_hand) < 1e-6 and tri.npv(market) > 0.0
flows = tri.cashflow_records(market).to_dict()
print(f"  out {flows['amount'][0]:,.2f} on {flows['payment_date'][0]}, back {flows['amount'][1]:,.2f} on {flows['payment_date'][1]}")
assert flows["amount"][0] == CASH and abs(flows["amount"][1] - repaid) < 1e-6

# --- 5. The basket's margin -----------------------------------------------------------
# The margin position sets the basket against the exposure, the cash plus the
# interest accrued so far (none yet, on the first day). Each bond is worth its
# dirty value on the curve, and covers that value less its haircut. What the
# lender requires is the exposure plus the haircuts; the excess is what the
# agent could release. The basket's haircut is the value-weighted one.
margin = hlx.bonds.repo_margin(tri, market)
holdings = hlx.bonds.tri_party_allocation(tri, market).to_dict()
assert abs(sum(holdings["collateral_value"]) - margin.collateral_value) < 1e-6
assert abs(sum(holdings["eligible_value"]) - margin.exposure - margin.excess) < 1e-6
value = eligible = 0.0
for bond, nominal, haircut in allocation:
    worth = nominal * bond.npv(market) / 100.0
    print(f"  {bond.maturity()}: worth {worth:,.2f}, haircut {haircut:.0%}, covers {worth * (1.0 - haircut):,.2f}")
    value += worth
    eligible += worth * (1.0 - haircut)
print(
    f"exposure {margin.exposure:,.2f}, collateral {margin.collateral_value:,.2f}, "
    f"required {margin.required:,.2f}, excess {margin.excess:,.2f}, haircut {margin.haircut:.6f}"
)
assert margin.exposure == CASH
assert abs(margin.collateral_value - value) < 1e-6
assert abs(margin.required - (CASH + value - eligible)) < 1e-6
assert abs(margin.excess - (eligible - CASH)) < 1e-6 and margin.excess > 0.0
assert abs(margin.haircut - (1.0 - eligible / value)) < 1e-12

# --- 6. The repo side ---------------------------------------------------------------------
# The cash borrower's trade is the same contract seen from the other side:
# cash in today, cash and interest out in February. Its value is the
# reverse's with the sign turned, and the basket it has posted is the same
# basket, with the same excess to ask back.
borrowed = gc_repo.tri_party_repo(
    MARKET_DATE, "3M", side=hlx.products.RepoSide.Repo, cash=CASH, repo_key=SCHEDULE, allocation=allocation, rate=RATE
)
print(f"repo {borrowed.npv(market):,.2f}, reverse {tri.npv(market):,.2f}")
assert borrowed.npv(market) == -tri.npv(market)
assert hlx.bonds.repo_margin(borrowed, market) == margin

# --- 7. An allocation the product refuses ---------------------------------------------------
# A tri-party repo with nothing allocated is an unsecured loan, not a repo, so
# the booking is refused with a reason, not valued as if it were covered.
try:
    gc_repo.tri_party_repo(
        MARKET_DATE, "3M", side=hlx.products.RepoSide.Reverse, cash=CASH, repo_key=SCHEDULE, allocation=[], rate=RATE
    )
    raise AssertionError("an empty allocation was booked")
except ValueError as refused:
    print(f"refused: {refused}")
    assert "needs an allocation" in str(refused)
