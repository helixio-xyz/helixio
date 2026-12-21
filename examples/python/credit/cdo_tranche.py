"""A synthetic CDO tranche on a credit index, in eight steps.

What it is
    A tranche slices an index pool's default losses by seniority. Protection
    on the 0-3% equity tranche pays the first 3% of pool losses; the 3-7%
    mezzanine pays the next 4%, once equity is wiped out; and so on up to the
    super senior. The protection buyer pays a running spread (and, for equity,
    usually an upfront) on the tranche's remaining notional. Tranches are how
    the market trades default correlation: how likely names are to default
    together, which decides whether pool losses land low or high in the
    capital structure.

Convention
    Standard index tranches reference the on-the-run index pool, keyed
    FAMILY.SERIESvVERSION, with the index's maturity and quarterly IMM premium
    dates (Act/360). Defaults are correlated by a one-factor Gaussian copula
    in the large-pool limit, each tranche read off a base-correlation skew:
    the correlation for each detachment point that reprices the 0-to-that
    tranche, the market's quoting convention for correlation. A credit event
    erodes tranches from the bottom by the loss and writes them down from the
    top by the recovery, and the remaining tranche is restated on the
    surviving pool.

What it shows
    1. the rates curve;
    2. the index curve and its base-correlation skew;
    3. the capital structure: the more senior, the tighter;
    4. buyer and seller, and a tranche at its par spread;
    5. the copula: fatter tails move the equity tranche;
    6. a finite pool tends to the large-pool limit;
    7. a credit event: equity absorbs the loss, the top is written down;
    8. correlation and credit risk: equity protection is short correlation.

Market
    `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared `market` module.
    The index hazard, recovery, base-correlation skew, pool notional and the
    credit event are made-up data for illustration, not a market record; the
    defaulted name is fictional.

Run (from examples/python)
    python -m credit.cdo_tranche
    cargo run -p helixio-examples --example credit-cdo_tranche
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

# Made-up data for illustration, not a market record. The index curve as a
# flat hazard with 40% recovery, the base-correlation skew by detachment (it
# rises with seniority, as the market's always has), a 50 million pool, and a
# default of one 0.8% name settled at a 30% auction recovery.
FAMILY = hlx.credit.CreditIndexFamily.CdxNaIg
HAZARD, RECOVERY = 0.0095, 0.40
SKEW = [(0.03, 0.32), (0.07, 0.41), (0.15, 0.52), (1.00, 0.70)]
POOL = 50_000_000.0
STRUCTURE = [(0.00, 0.03), (0.03, 0.07), (0.07, 0.15), (0.15, 1.00)]
DEFAULTED, WEIGHT, AUCTION, EVENT = "DUNMORE", 0.008, 0.30, dt.date(2026, 11, 18)

series = hlx.credit.on_the_run(FAMILY, MARKET_DATE)
identity = f"{FAMILY}.{series}v1"


def tranche(attach, detach, spread=0.0100, **terms):
    """Five years of protection on the attach-detach slice of the pool."""
    return hlx.products.cdo_tranche(
        FAMILY, MARKET_DATE, series, "5Y", pool_notional=POOL, attach=attach, detach=detach, coupon=spread, **terms
    )


def correlated(shift=0.0):
    """The rates with the index curve and the skew, every node moved by `shift`."""
    skew = hlx.curves.BaseCorrelation([(d, rho + shift) for d, rho in SKEW])
    return rates.with_credit_curve(
        identity, hlx.curves.SurvivalCurve.flat_hazard(MARKET_DATE, HAZARD), recovery=RECOVERY
    ).with_base_correlation(identity, skew)


# --- 1. Mark the rates curve ---------------------------------------------------
# Tranche premium and loss payments discount on USD SOFR OIS.
rates = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
)
print("rates:", rates.contents()[:2])

# --- 2. The index curve and the skew ----------------------------------------------
# The pool's names default, on average, at the index curve's hazard; the skew
# says how together. Both are pinned under the series' identity, so a tranche
# on this series finds them.
market = correlated()
print(f"{identity}: hazard {HAZARD:.2%}, recovery {RECOVERY:.0%}, skew {SKEW}")

# --- 3. The capital structure -------------------------------------------------------
# Each tranche's par spread is the running spread at which its premium pays
# for its expected loss. Losses hit the bottom first, so equity is the widest
# by far and each more senior tranche tighter than the one below it.
pars = [tranche(a, d).par_spread(market) for a, d in STRUCTURE]
for (a, d), par in zip(STRUCTURE, pars):
    print(f"  {a:4.0%}-{d:4.0%}  par spread {par * 1e4:9.2f}bp")
assert all(lower > upper > 0.0 for lower, upper in zip(pars, pars[1:])), "the more senior, the tighter"

# --- 4. Buyer, seller and par -------------------------------------------------------
# The protection seller holds the buyer's value with the sign turned; a
# tranche struck at its par spread is worth nothing. Equity at 100bp running
# pays far less than its risk, so the buyer's contract is worth a lot: in
# practice the equity tranche trades with an upfront.
equity = tranche(0.00, 0.03)
seller = tranche(0.00, 0.03, side="seller")
at_par = tranche(0.00, 0.03, spread=pars[0])
print(f"equity at 100bp: buyer {equity.npv(market):,.2f}  seller {seller.npv(market):,.2f}  at par {at_par.npv(market):.2e}")
assert seller.npv(market) == -equity.npv(market)
assert abs(at_par.npv(market)) < 1e-6

# --- 5. The copula ----------------------------------------------------------------------
# The double-t copula, four degrees of freedom on the common factor and on
# each name, has fatter tails than the Gaussian: more weight on many names
# defaulting together. The equity tranche's spread moves with it.
student = tranche(0.00, 0.03, factor_dof=4.0, idiosyncratic_dof=4.0).par_spread(market)
print(f"equity par: Gaussian {pars[0] * 1e4:.2f}bp, double-t(4) {student * 1e4:.2f}bp")
assert abs(student - pars[0]) > 1e-4, "the copula moves the equity spread"

# --- 6. A finite pool --------------------------------------------------------------------
# The large-pool limit treats the pool as infinitely many small names. With a
# stated number of identical names the count of defaults is binomial given the
# factor; the more names, the closer the limit. A pool of no names is refused.
small = tranche(0.00, 0.03, names=125).par_spread(market)
large = tranche(0.00, 0.03, names=10_000).par_spread(market)
print(f"equity par: 125 names {small * 1e4:.2f}bp, 10,000 names {large * 1e4:.2f}bp, limit {pars[0] * 1e4:.2f}bp")
assert abs(large - pars[0]) < abs(small - pars[0])
try:
    tranche(0.00, 0.03, names=0)
except ValueError as refused:
    print("no names:", refused)
else:
    raise AssertionError("a pool of no names must be refused")

# --- 7. A credit event --------------------------------------------------------------------
# Dunmore, 0.8% of the pool, defaults and recovers 30%. The pool loses 0.8% x
# 70% = 0.56%, which the equity tranche absorbs from the bottom: its buyer is
# paid that loss, and its detachment, restated on the 99.2% of the pool that
# survives, falls. The 30% recovered is written off the top of the capital
# structure, so the super senior shrinks and pays no loss.
loss = WEIGHT * (1.0 - AUCTION)
_, eroded = hlx.credit.after_credit_event(equity, DEFAULTED, WEIGHT, AUCTION, EVENT)
_, topped = hlx.credit.after_credit_event(tranche(0.15, 1.00), DEFAULTED, WEIGHT, AUCTION, EVENT)
print(eroded)
print(topped)
assert abs(eroded.protection() - POOL * loss) < 1e-6
assert abs(eroded.detach() - (0.03 - loss) / (1.0 - WEIGHT)) < 1e-12 and eroded.write_down() == 0.0
assert topped.protection() == 0.0 and abs(topped.write_down() - POOL * WEIGHT * AUCTION) < 1e-6

# --- 8. Correlation and credit risk ---------------------------------------------------------
# More correlation means names default together or not at all: the chance of
# a small loss falls, so equity's expected loss falls and its protection is
# worth less. The equity buyer is short correlation, its risk on the 3%
# detachment's node; moving the whole skew one point agrees. It is long
# credit protection (positive CS01) and loses when recovery rises.
book = hlx.Book().add("CDX-0-3-BUY", equity, 1.0)
book.attach_market(market)
report = book.report([hlx.risk.credit.CORRELATION, hlx.risk.credit.CS01, hlx.risk.credit.RECOVERY01])
print(report)
by_tranche = report.where(measure="CORRELATION")
correlation = list(zip(by_tranche["label"], by_tranche["value"]))
cs01 = report.where(measure="CS01").one("value")
recovery01 = report.where(measure="RECOVERY01").one("value")
bumped = equity.npv(correlated(0.01)) - equity.npv(market)
total = sum(v for _, v in correlation)
print(f"correlation risk {total:,.2f} per point, one point by hand {bumped:,.2f}")
assert total < 0.0 and cs01 > 0.0 and recovery01 < 0.0
assert all(label.endswith("3%") for label, _ in correlation), "on the equity detachment's node"
assert abs(bumped - total) < 0.02 * abs(total)
delta, gamma = hlx.credit.tranche_correlation_risk(equity, market)
assert abs(delta * 0.01 - total) < 1e-8 * abs(total)
print(f"parallel gamma {gamma * 0.0001:.2f} per point squared")
