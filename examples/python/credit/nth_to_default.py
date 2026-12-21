"""An nth-to-default basket: protection on the first, second... default, in eight steps.

What it is
    A basket default swap references a small list of names. A first-to-default
    swap pays the loss on whichever name defaults first and then ends; a
    second-to-default pays only once two have defaulted, on the second. The
    buyer pays a running spread until the trigger default. The seller of a
    first-to-default earns more than any single name pays, for taking the
    risk of the worst of several; how much more depends on how correlated the
    defaults are.

Convention
    Booked on the standard CDS calendar (quarterly IMM premium dates,
    Act/360, the 20 June or 20 December maturity), each name keyed by its full
    credit identity and priced on its own survival curve and recovery. Default
    times are joined by a one-factor copula, Gaussian or double-t, its
    correlation either stated in the contract or read from the market under a
    key; only a market correlation carries a risk row, because only it can
    move.

What it shows
    1. the rates curve;
    2. the names, each on its own curve, and their single-name spreads;
    3. first to default lies between the widest name and the sum of all;
    4. each later default is cheaper than the one before;
    5. correlation: the more correlated, the cheaper the first default;
    6. buyer and seller, par, and a contract-term correlation;
    7. the double-t copula moves the spread;
    8. risk: correlation, recovery per name, and credit.

Market
    `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared `market` module.
    The four names, their hazards, the recovery and the basket correlation are
    made-up data for illustration, not a market record; every name is
    fictional.

Run (from examples/python)
    python -m credit.nth_to_default
    cargo run -p helixio-examples --example credit-nth_to_default
"""

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

# Made-up data for illustration, not a market record. Four fictional
# investment-grade names on flat hazards with 40% recovery, and the basket's
# default correlation as the desk marks it, under the key "BIRDS".
NAMES = {"ORIOLE": 0.018, "PELICAN": 0.014, "QUILLON": 0.011, "ROSEWAY": 0.008}
RECOVERY, CORRELATION, KEY = 0.40, 0.30, "BIRDS"
NOTIONAL, SPREAD = 15_000_000.0, 0.0300


def correlated(rho):
    """The rates with every name's curve and the basket correlation `rho`."""
    market = rates
    for name, hazard in NAMES.items():
        market = market.with_credit_curve(
            f"{name}/SeniorUnSec/XR14/USD", hlx.curves.SurvivalCurve.flat_hazard(MARKET_DATE, hazard), RECOVERY
        )
    return market.with_basket_correlation(KEY, rho)


def basket(n, spread=SPREAD, **terms):
    """Five years of nth-to-default protection on the four names."""
    if "correlation" not in terms:
        terms["correlation_key"] = KEY
    return hlx.products.nth_to_default_swap(
        MARKET_DATE, list(NAMES), n, "USD", "5Y", notional=NOTIONAL, coupon=spread, **terms
    )


# --- 1. Mark the rates curve ---------------------------------------------------
# Premium and default payments discount on USD SOFR OIS.
rates = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
)
print("rates:", rates.contents()[:2])

# --- 2. The names and their single-name spreads ---------------------------------
# Each name's survival curve under its identity, as for a single-name CDS, and
# the basket's correlation under a key. The single-name par spreads are the
# yardstick: each sits near its hazard x (1 - recovery).
market = correlated(CORRELATION)
singles = [
    hlx.products.credit_default_swap(MARKET_DATE, name, "USD", "5Y", notional=1.0, coupon=0.0100).par_spread(market)
    for name in NAMES
]
for name, spread in zip(NAMES, singles):
    print(f"  {name:<8} single-name 5Y {spread * 1e4:7.2f}bp")

# --- 3. First to default ---------------------------------------------------------
# The first default is at least as likely as the riskiest name's own, so the
# first-to-default spread is wider than the widest single name; it is at most
# the chance that any of them defaults, so narrower than the sum of all four,
# which is what four separate contracts would cost.
first = basket(1).par_spread(market)
print(f"first to default {first * 1e4:.2f}bp")
assert max(singles) < first < sum(singles)

# --- 4. Later defaults --------------------------------------------------------------
# A second default needs a first, a third needs two: each later trigger is
# less likely, so each is cheaper than the one before.
nth = [basket(n).par_spread(market) for n in range(1, len(NAMES) + 1)]
print("nth to default:", [f"{s * 1e4:.2f}bp" for s in nth])
assert nth[0] == first
assert all(a > b > 0.0 for a, b in zip(nth, nth[1:])), "each later default is cheaper"

# --- 5. Correlation -------------------------------------------------------------------
# With independent defaults the first to default is close to the sum of the
# names. The more correlated they are, the more they default together or not
# at all: the chance of at least one default falls towards the riskiest
# name's own, and the first-to-default spread with it.
by_rho = [(rho, basket(1).par_spread(correlated(rho))) for rho in (0.0, 0.3, 0.6, 0.9)]
for rho, spread in by_rho:
    print(f"  correlation {rho:.1f}: first to default {spread * 1e4:.2f}bp")
assert all(a[1] > b[1] for a, b in zip(by_rho, by_rho[1:])), "more correlation, cheaper first default"

# --- 6. Buyer, seller and par -------------------------------------------------------------
# At 300bp running the buyer pays more than the first default's par spread, so
# its contract has a negative value; the seller holds the opposite, and a
# basket struck at par is worth nothing. A correlation written into the
# contract at the same 30% gives the same value as the market's.
buyer = basket(1).npv(market)
seller = basket(1, side="seller").npv(market)
at_par = basket(1, spread=first).npv(market)
stated = basket(1, correlation=CORRELATION).npv(market)
print(f"buyer {buyer:,.2f}  seller {seller:,.2f}  at par {at_par:.2e}  contract correlation {stated:,.2f}")
assert (buyer < 0.0) == (first < SPREAD)
assert seller == -buyer and abs(at_par) < 1e-6
assert abs(stated - buyer) < 1e-6

# --- 7. The copula ------------------------------------------------------------------------
# The double-t copula, four degrees of freedom on the factor and on each name,
# puts more weight on joint defaults in the tails than the Gaussian at the same
# correlation, so the first default's spread moves.
student = basket(1, factor_dof=4.0, idiosyncratic_dof=4.0).par_spread(market)
print(f"first to default: Gaussian {first * 1e4:.2f}bp, double-t(4) {student * 1e4:.2f}bp")
assert abs(student - first) > 1e-5

# --- 8. Risk ------------------------------------------------------------------------------
# The first-to-default buyer is short correlation: one point more loses money,
# and a one-point move of the market's correlation agrees. Recovery risk comes
# one row per name (a higher recovery pays less on default), and the buyer is
# long credit protection (positive CS01). A correlation stated in the
# contract cannot move, so it has no risk row.
book = hlx.Book().add("BIRDS-FTD", basket(1), 1.0)
book.attach_market(market)
report = book.report([hlx.risk.credit.CORRELATION, hlx.risk.credit.RECOVERY01, hlx.risk.credit.CS01])
print(report)
correlation = report.where(measure="CORRELATION").one("value")
recoveries = report.where(measure="RECOVERY01")["value"]
cs01 = report.where(measure="CS01").one("value")
bumped = basket(1).npv(correlated(CORRELATION + 0.01)) - buyer
print(f"correlation {correlation:,.2f} per point, one point by hand {bumped:,.2f}")
assert correlation < 0.0 and abs(bumped - correlation) < 0.02 * abs(correlation)
assert len(recoveries) == len(NAMES) and all(v < 0.0 for v in recoveries) and cs01 > 0.0
fixed_book = hlx.Book().add("BIRDS-FTD-FIXED", basket(1, correlation=CORRELATION), 1.0)
fixed_book.attach_market(market)
fixed_rows = fixed_book.report([hlx.risk.credit.CORRELATION, hlx.risk.credit.CS01]).to_dict()
assert "CORRELATION" not in fixed_rows["measure"], "a contract-term correlation carries no risk row"
