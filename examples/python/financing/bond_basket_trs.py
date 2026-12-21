"""A total return swap on a basket of bonds: three bonds, one funding leg, in seven steps.

What it is
    A total return swap (TRS) on a basket pays its receiver everything a
    portfolio of bonds earns, coupons and price changes, against one funding
    leg on the cash the portfolio would have cost. It is how a fund takes a
    whole bond portfolio synthetically in a single trade, and how a dealer
    who holds the bonds finances them: the dealer earns the funding, and
    hedges by repoing each bond out, some as general collateral (GC) and some
    "special", in demand and so cheaper to finance.

Convention
    A constituent is a bond, a weight and a starting clean price. The weight
    is face of that bond per unit of the package notional, so 0.5 on 10
    million is 5 million face. Each reset period the receiver is paid the
    weighted sum of the bonds' clean price changes plus the coupons paid in
    the period, each bond carried forward on its own repo curve, and pays
    funding on the financed cash, notional x the weighted opening dirty price /
    100, accruing Act/360. No funding index is named here, so funding
    projects off the USD discount curve (SOFR) plus the margin.

What it shows
    1. the rates curve;
    2. two repo curves: GC, and a special under it;
    3. the basket swap: one funding leg on the weighted opening dirty price;
    4. its value is the weighted sum of the single-bond swaps;
    5. the payer of the total return is the receiver's mirror;
    6. the fair funding margin: a weighted repo spread;
    7. rate and repo risk add up over the bonds.

Limitations
    A reset in the past must be restated with the prices struck then, as for
    the single-bond swap (`financing.bond_trs` shows that). The weights are
    fixed face amounts: the basket does not rebalance.

Market
    `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared `market` module.
    The repo spreads, the three bonds, their weights, the notional and the
    reset dates are made-up data for illustration, not a market record.

Run (from examples/python)
    python -m financing.bond_basket_trs
    cargo run -p helixio-examples --example financing-bond_basket_trs
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

# Made-up data for illustration, not a market record. GC repo 12bp under SOFR
# and a special 40bp under GC; three notes as (issued, maturity, coupon,
# weight, repo curve), the 2035 the special; a one-year swap on 10 million
# resetting quarterly.
GC_SPREAD = [(dt.date(2027, 11, 2), -0.0012)]
SPECIAL_SPREAD = [(dt.date(2027, 11, 2), -0.0040)]
NOTES = [
    (dt.date(2024, 8, 15), dt.date(2029, 8, 15), 0.0375, 0.5, "USGC"),
    (dt.date(2024, 11, 15), dt.date(2031, 11, 15), 0.0400, 0.3, "USGC"),
    (dt.date(2025, 5, 15), dt.date(2035, 5, 15), 0.0450, 0.2, "SPECIAL"),
]
NOTIONAL = 10_000_000.0
RESETS = [dt.date(2026, 11, 2), dt.date(2027, 2, 2), dt.date(2027, 5, 3), dt.date(2027, 8, 2), dt.date(2027, 11, 2)]


def basket_swap(**terms):
    """The total return of the basket, received, on the package's GC curve."""
    return hlx.products.bond_basket_total_return_swap(
        constituents, notional=NOTIONAL, reset_schedule=RESETS, repo_key="USGC", **terms
    )


def risk(trades):
    """DV01 and REPO01 of `(name, instrument, quantity)` trades, in one book."""
    book = hlx.Book(market=market)
    for name, instrument, quantity in trades:
        book = book.add(name, instrument, quantity)
    report = book.report([hlx.risk.rates.DV01, hlx.risk.rates.REPO01])
    return report.where(measure="DV01").one("value"), report.where(measure="REPO01").one("value")


# --- 1. Mark the rates curve ---------------------------------------------------
# The swap's payments discount on USD SOFR OIS, and its funding projects there.
rates = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
)
print("rates:", rates.contents()[:2])

# --- 2. The repo curves -----------------------------------------------------------
# The dealer paying the return holds the bonds and finances each in repo. Two
# of them finance at GC, a spread under SOFR; the 2035 is special, a further
# spread under GC. A lower repo rate discounts less, so the special's factor
# is the higher.
market = (
    rates
    .with_repo_spread("USGC", hlx.curves.RepoSpreadCurve(MARKET_DATE, GC_SPREAD), "discount(USD)")
    .with_repo_spread("SPECIAL", hlx.curves.RepoSpreadCurve(MARKET_DATE, SPECIAL_SPREAD), "repo(USGC)")
)
gc, special = market.repo_discount("USGC", RESETS[-1]), market.repo_discount("SPECIAL", RESETS[-1])
print(f"repo discount to a year: GC {gc:.8f}, special {special:.8f}")
assert market.discount_factor("USD", RESETS[-1]) < gc < special

# --- 3. The basket swap ---------------------------------------------------------------
# Each note enters at its clean price today, with its weight and the repo
# curve it is carried on. The package has one funding leg, on the cash the
# whole portfolio costs: notional x the weighted opening dirty price / 100. Each
# Return row is the weighted price change plus coupons of all three notes.
bonds = [
    hlx.products.fixed_rate_bond("USD", issued, maturity, coupon=coupon, frequency=hlx.dates.Frequency.SemiAnnual, day_count=hlx.dates.DayCountFraction.ActActIcma)
    for issued, maturity, coupon, _, _ in NOTES
]
prices = [hlx.bonds.forward_price(bond, market, MARKET_DATE, hlx.bonds.PriceBasis.Clean, repo_key=note[4]) for bond, note in zip(bonds, NOTES)]
constituents = [
    {"bond": bond, "weight": note[3], "initial_price": price, "repo_key": note[4]}
    for bond, note, price in zip(bonds, NOTES, prices)
]
swap = basket_swap()
carried_on = [key for role, key in swap.market_data_needs() if role == "repo_basket"]
print(f"{swap.product()} on {len(constituents)} bonds, carried on {carried_on}")
for note, price in zip(NOTES, prices):
    print(f"  {note[2]:.2%} {note[1]} weight {note[3]:.1f} from {price:.6f}")
table = swap.cashflow_records(market)
print(table)
rows = table.to_dict()
cash = NOTIONAL * sum(c["weight"] * (c["initial_price"] + c["bond"].accrued(RESETS[0])) for c in constituents) / 100.0
value = swap.npv(market)
print(f"financed cash {cash:,.2f}; value to the receiver {value:,.2f}")
assert swap.product() == hlx.products.ProductKind.BondTotalReturnSwap and carried_on == [note[4] for note in NOTES]
assert all(abs(n - cash) < 1e-6 for kind, n in zip(rows["kind"], rows["notional"]) if kind == "Funding")
assert abs(sum(rows["pv"]) - value) < 1e-6

# --- 4. The weighted sum of the single-bond swaps ----------------------------------------
# The basket is replicated: it is worth what the three single-bond swaps on
# the same terms are worth, each on the full notional and scaled by its
# weight. Each is worth less than nothing to the receiver, who pays SOFR flat
# for a bond the dealer finances below SOFR; the special gives up the most.
singles = [
    hlx.products.bond_total_return_swap(bond, notional=NOTIONAL, initial_price=price, reset_schedule=RESETS, repo_key=key)
    for bond, price, key in ((c["bond"], c["initial_price"], c["repo_key"]) for c in constituents)
]
shares = [note[3] * single.npv(market) for note, single in zip(NOTES, singles)]
for note, share in zip(NOTES, shares):
    print(f"  {note[2]:.2%} {note[1]} on {note[4]}: share {share:,.2f}")
print(f"sum of the shares {sum(shares):,.2f}, the basket {value:,.2f}")
assert abs(sum(shares) - value) < 1e-6
assert shares[2] / NOTES[2][3] < min(shares[0] / NOTES[0][3], shares[1] / NOTES[1][3]) < 0.0

# --- 5. Receiver and payer --------------------------------------------------------------
# The dealer paying the total return holds every row with the sign turned.
payer = basket_swap(side=hlx.products.TotalReturnSide.Payer)
print(f"payer {payer.npv(market):,.2f}")
assert payer.npv(market) == -value

# --- 6. The fair funding margin -------------------------------------------------------------
# The par spread is the margin over SOFR at which the swap is worth nothing.
# It is negative: the receiver should pay about what the bonds cost to
# finance, a blend of the GC and special spreads under SOFR, so it lies
# between the two. By hand it is the value over the funding annuity, the
# financed cash x each period's Act/360 fraction, discounted.
fair = swap.par_spread(market)
annuity = sum(
    n * tau * df
    for kind, n, tau, df in zip(rows["kind"], rows["notional"], rows["year_fraction"], rows["discount_factor"])
    if kind == "Funding"
)
restruck = basket_swap(funding_margin=fair).npv(market)
print(f"fair funding margin {fair * 1e4:+.2f}bp, by hand {value / annuity * 1e4:+.2f}bp; restruck {restruck:.6f}")
assert abs(restruck) < 1e-6 and abs(fair - value / annuity) < 1e-12
assert GC_SPREAD[0][1] + SPECIAL_SPREAD[0][1] < fair < GC_SPREAD[0][1]

# --- 7. Risk ---------------------------------------------------------------------------------
# DV01 is the value change for 1bp on the rates curve, REPO01 for 1bp on the
# repo curves. The receiver is long the bonds, so it loses when rates rise;
# a higher repo rate raises the forward prices it is paid on, so it gains.
# Both add up over the single-bond swaps held at their weights.
dv01, repo01 = risk([("BASKET", swap, 1.0)])
parts_dv01, parts_repo01 = risk([(f"NOTE-{i}", single, note[3]) for i, (note, single) in enumerate(zip(NOTES, singles))])
print(f"DV01 {dv01:,.2f}, the bonds' {parts_dv01:,.2f}; REPO01 {repo01:,.2f}, the bonds' {parts_repo01:,.2f}")
assert dv01 < 0.0 < repo01
assert abs(dv01 - parts_dv01) < 1e-6 and abs(repo01 - parts_repo01) < 1e-6
