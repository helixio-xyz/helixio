"""A repo: cash borrowed against a bond, its haircut, term and open, in eight steps.

What it is
    In a repurchase agreement (repo) one side sells a bond for cash today and
    agrees to buy it back on a later date for the cash plus interest at the
    repo rate. Economically it is a loan secured on the bond: the cash
    borrower ("repo") funds a bond position, the cash lender ("reverse repo")
    earns a secured rate. Dealers finance their inventory this way every
    night; money funds lend cash this way. General collateral (GC) is any bond
    from an agreed basket and trades near the overnight rate; a bond in demand
    trades "special", at a lower rate, because lenders want that very bond.

Convention
    USD general-collateral repo: same-day start, money-market interest on
    Act/360, repaid with the principal at the far date. The cash is the
    bond's price on its nominal, divided by the margin ratio (GMRA): a ratio of
    1.02 lends 2% less cash than the collateral is worth, and the haircut is
    1 - 1/ratio. A coupon paid during a classic repo is passed back to the
    seller ("manufactured"); in a buy/sell-back it is netted into the
    repurchase price. An open repo has no far date: it rolls each day until
    either side ends it. Repo rates are marked as simple spreads over a base
    curve, GC over SOFR and a special over GC, fitted exactly to term repo
    rates.

What it shows
    1. the rates curve;
    2. the GC repo curve, fitted to term repo rates;
    3. a special, marked over GC;
    4. a term repo: repo and reverse, par, and its two cashflows;
    5. the haircut and the margin position;
    6. a coupon inside the term: classic against buy/sell-back;
    7. the same repo on special collateral;
    8. an open repo, valued as the repo ending tomorrow.

Limitations
    Partial in this release: an open repo's rate is the booked one, not
    re-agreed each day; a repo spread is fitted only to term repos quoted from
    its reference date; a tri-party basket is the allocation the caller
    states, not the agent's substitution rules.

Market
    `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared `market` module.
    The term repo rates, the special spread and the bond and repo terms are
    made-up data for illustration, not a market record.

Run (from examples/python)
    python -m financing.repo
    cargo run -p helixio-examples --example financing-repo
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

# Made-up data for illustration, not a market record. USD GC term repo rates,
# simple Act/360 from today (overnight, about one, three and six months); one
# Treasury-like issue trading 25bp special to GC; and the collateral, a 4%
# note maturing February 2034, at a dirty price of 101.50.
GC_TERM_RATES = [
    (dt.date(2026, 11, 3), 0.0393),
    (dt.date(2026, 12, 2), 0.0389),
    (dt.date(2027, 2, 2), 0.0381),
    (dt.date(2027, 5, 3), 0.0372),
]
SPECIAL = [(dt.date(2027, 5, 3), -0.0025)]
NOMINAL, PRICE = 20_000_000.0, 101.50
THREE_MONTHS = dt.date(2027, 2, 2)


def accrual(day):
    """Act/360 from the close."""
    return (day - MARKET_DATE).days / 360.0


# --- 1. Mark the rates curve ---------------------------------------------------
# Repo curves are marked as spreads over the SOFR OIS discount curve, the
# overnight secured rate's own curve.
rates = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
)
print("rates:", rates.contents()[:2])

# --- 2. The GC repo curve ---------------------------------------------------------
# The desk quotes GC as simple rates for terms from today. Each pillar of the
# spread curve is that rate less SOFR's own simple rate to the date, so the
# repo discount factor at every quote is exactly 1 / (1 + rate x tau): the
# curve gives back the rates it was marked from.
gc = hlx.curves.RepoSpreadCurve.from_term_rates(rates.curve("discount(USD)"), GC_TERM_RATES)
market = rates.with_repo_spread("USGC", gc, "discount(USD)")
for day, rate in GC_TERM_RATES:
    print(f"  GC to {day}: {rate:.4%}, spread over SOFR {gc.spread(day) * 1e4:+.2f}bp")
    assert abs(market.repo_discount("USGC", day) - 1.0 / (1.0 + rate * accrual(day))) < 1e-14
assert gc.day_count() == hlx.dates.DayCountFraction.Act360

# --- 3. A special -------------------------------------------------------------------
# A special is marked as a spread under GC, so it moves with GC and the desk
# marks only the specialness. Chained, the spreads add in simple-rate space,
# and the special's discount factor is above GC's: the cash lender earns less.
market = market.with_repo_spread("UST-2034", hlx.curves.RepoSpreadCurve(MARKET_DATE, SPECIAL), "repo(USGC)")
print(f"repo(UST-2034) over {market.repo_base('UST-2034')}")
assert market.repo_base("UST-2034") == "repo(USGC)"
assert market.repo_discount("UST-2034", THREE_MONTHS) > market.repo_discount("USGC", THREE_MONTHS)

# --- 4. A term repo --------------------------------------------------------------------
# Three months on the USD GC template: the desk repos out 20 million of the
# note at 101.50, borrowing 20.3 million, at the three-month GC rate. Struck at
# the market's own rate it is worth nothing; the reverse repo is its mirror.
# Its two cashflows are the cash received today and the cash plus interest
# repaid in February.
gc_repo = hlx.templates.get("USD-GC-REPO")
bond = hlx.products.fixed_rate_bond(
    "USD", dt.date(2024, 2, 15), dt.date(2034, 2, 15), coupon=0.04, frequency=hlx.dates.Frequency.SemiAnnual, day_count=hlx.dates.DayCountFraction.ActActIcma
)


def repo(end, side=hlx.products.RepoSide.Repo, rate=0.0381, **terms):
    """A repo on the GC template against the note, financed on `repo_key`."""
    terms.setdefault("repo_key", "USGC")
    return gc_repo.repo(MARKET_DATE, end, side=side, collateral=bond, price=PRICE, rate=rate, face=NOMINAL, **terms)


term = repo("3M")
reverse = repo("3M", side=hlx.products.RepoSide.Reverse)
print(f"3M repo {term.npv(market):.6f}, reverse {reverse.npv(market):.6f}, dates {dict(term.contract_dates())}")
assert abs(term.npv(market)) < 1e-6 and reverse.npv(market) == -term.npv(market)
table = term.cashflow_records(market)
print(table)
flows = table.to_dict()
cash = NOMINAL * PRICE / 100.0
repaid = cash * (1.0 + 0.0381 * accrual(THREE_MONTHS))
assert abs(flows["amount"][0] - cash) < 1e-6 and abs(flows["amount"][1] - repaid) < 1e-6
assert abs(sum(flows["pv"]) - term.npv(market)) < 1e-6

# On the start date the cash lender has earned no interest yet. Outstanding
# cash discounts the repayment, while accrual reports the principal at par.
balance = repo("3M", side=hlx.products.RepoSide.Reverse, valuation=hlx.products.RepoValuation.Accrual)
outstanding = repo("3M", side=hlx.products.RepoSide.Reverse, valuation=hlx.products.RepoValuation.OutstandingCash)
secured = repo("3M", side=hlx.products.RepoSide.Reverse, valuation=hlx.products.RepoValuation.Accrual, include_security_leg=True)
assert abs(balance.npv(market) - cash) < 1e-6
assert abs(outstanding.npv(market) - cash - reverse.npv(market)) < 1e-6
print(f"accrued cash {balance.npv(market):.2f}, less dirty collateral {secured.npv(market):.2f}")

# Only trades without an explicit valuation inherit the book convention.
book = hlx.Book([("inherits", reverse, 1.0)], market=market, repo_valuation=hlx.products.RepoValuation.Accrual)
assert abs(book.npv() - balance.npv(market)) < 1e-6

# --- 5. The haircut and the margin ----------------------------------------------------
# At a 102% margin ratio the lender advances the collateral's value over 1.02,
# a haircut of 1 - 1/1.02. The margin position compares the collateral's
# value now against what the exposure requires: the exposure times the ratio.
# A positive excess means the cash borrower has posted more than it must.
two_percent = hlx.bonds.repo_margin(repo("3M", haircut=0.02), market)
assert abs(two_percent.exposure - cash * 0.98) < 1e-6
trade = repo("3M", margin_ratio=1.02)
margined = hlx.bonds.repo_margin(trade, market)
# A one-point drop requires the borrower to post cash. Assume it settles.
call = hlx.bonds.repo_margin_call(trade, market, price=PRICE - 1.0)
assert abs(call["transfer"] + NOMINAL / 100.0) < 1e-6
replacement = hlx.bonds.substitute_repo_collateral(trade, collateral=bond, face=NOMINAL * 1.01)
next_call = hlx.bonds.repo_margin_call(replacement, market, price=PRICE, balance=call["projected_balance"])
assert abs(next_call["transfer"] - (cash * 0.01 + NOMINAL / 100.0)) < 1e-6
print(
    f"exposure {margined.exposure:,.2f}, collateral {margined.collateral_value:,.2f}, "
    f"required {margined.required:,.2f}, excess {margined.excess:,.2f}, haircut {margined.haircut:.6f}"
)
assert abs(margined.exposure - cash / 1.02) < 1e-6
assert abs(margined.haircut - (1.0 - 1.0 / 1.02)) < 1e-12
assert abs(margined.required - 1.02 * margined.exposure) < 1e-6
assert abs(margined.excess - (margined.collateral_value - margined.required)) < 1e-6

# --- 6. A coupon inside the term -------------------------------------------------------
# Six months to May crosses the note's 15 February coupon. In a classic repo
# the cash lender, who holds the bond, passes it straight back to the seller;
# in a buy/sell-back it stays with the buyer and is netted off the repurchase
# price. So the seller's cash leg is worth almost a coupon more in the
# buy/sell-back (the coupon less the interest on it to May); with the
# collateral beside each, the two packages are worth the same to far less.
classic = repo(dt.date(2027, 5, 3), rate=0.0372)
sell_back = repo(dt.date(2027, 5, 3), rate=0.0372, coupons=hlx.products.CouponTreatment.BuySellBack)
coupon = NOMINAL * 0.04 / 2.0
gap = sell_back.npv(market) - classic.npv(market)
packages = hlx.bonds.package_value(classic, market), hlx.bonds.package_value(sell_back, market)
print(f"one coupon {coupon:,.2f}; cash legs differ by {gap:,.2f}; packages {packages[0]:,.2f} {packages[1]:,.2f}")
assert 0.98 * coupon < gap < coupon
assert abs(packages[0] - packages[1]) < 0.01 * coupon
package_rate = hlx.bonds.package_par_rate(sell_back, market)
print(f"Buy/sell-back package par rate {package_rate:.6%}")

# --- 7. Special collateral --------------------------------------------------------------
# Financed against the special issue, the same repo at the GC rate pays more
# interest than that bond's repo market charges: the cash borrower overpays,
# and its position is worth less than nothing. Struck at the special's own
# three-month rate, it is worth nothing again.
special_rate = (1.0 / market.repo_discount("UST-2034", THREE_MONTHS) - 1.0) / accrual(THREE_MONTHS)
on_special = repo("3M", repo_key="UST-2034")
at_special = repo("3M", rate=special_rate, repo_key="UST-2034")
print(f"special 3M rate {special_rate:.4%}; at GC {on_special.npv(market):,.2f}, at special {at_special.npv(market):.6f}")
assert special_rate < 0.0381
assert on_special.npv(market) < 0.0 and abs(at_special.npv(market)) < 1e-6

# --- 8. An open repo --------------------------------------------------------------------
# Booked with no far date, either side may end an open repo on a business
# day's notice, so each day it is valued, risked and tabled as the repo that
# ends on the next business day. At the overnight GC rate it is worth nothing,
# exactly as the overnight term repo is.
open_repo = repo("open", rate=0.0393)
overnight = repo(dt.date(2026, 11, 3), rate=0.0393)
print(f"open {open_repo.npv(market):.6f} (dates {dict(open_repo.contract_dates())}), overnight {overnight.npv(market):.6f}")
assert abs(open_repo.npv(market) - overnight.npv(market)) < 1e-9
assert "end" not in dict(open_repo.contract_dates()), "an open repo has no far date"
agreed = hlx.bonds.terminate_repo(open_repo, "2026-11-03")
assert abs(agreed.npv(market) - overnight.npv(market)) < 1e-9
