"""Base correlation from tranche quotes, and the index skew, in six steps.

What it is
    Index tranches are quoted in price, not in correlation: an upfront paid
    for protection on each slice of the pool's losses. Base correlation is the
    market's way to turn those prices into one comparable number per
    detachment point: the correlation at which the 0-to-detachment tranche
    reprices. Solved from the bottom up, the numbers form the correlation
    skew, off which any other slice of the same pool, a bespoke tranche, is
    priced. The index skew is the companion adjustment on the other side: the
    scaling of the constituents' own curves that makes them add up to the
    index's quote, so tranche and single-name risk sit on one consistent pool.

Convention
    CDX.NA.IG tranches attach and detach at 0-3-7-15%. Equity pays 500bp
    running and the rest 100bp, quarterly on the IMM dates (Act/360); the
    quote is the upfront the protection buyer pays, in per cent of the
    tranche's notional (negative when the buyer receives it). Defaults are
    correlated by a one-factor Gaussian copula in the large-pool limit. A
    mezzanine tranche is the difference of two base tranches, each at its own
    detachment's correlation, read linearly between the solved pillars and
    flat beyond them. The index skew is one hazard multiplier per index
    maturity, applied to every constituent's curve.

What it shows
    1. the rates curve and the index curve;
    2. tranche quotes, and the base correlation calibrated to them;
    3. every quoted tranche reprices to its quote;
    4. a bespoke 5-8% tranche priced between the pillars;
    5. expected loss: correlation moves loss between tranches, never the total;
    6. the index skew: constituents scaled to add up to the index.

Limitations
    The 15-100% super senior is not a calibration quote: the whole pool's
    loss does not depend on correlation, so no correlation at 100% is implied
    by it; its price follows from the three below it.

Market
    `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared `market` module.
    The index hazard, recovery, tranche upfronts, pool notional and the five
    constituents with their hazards are made-up data for illustration, not a
    market record; the constituents are fictional, a toy stand-in for the 125
    names of the real index.

Run (from examples/python)
    python -m credit.base_correlation
    cargo run -p helixio-examples --example credit-base_correlation
"""

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

# Made-up data for illustration, not a market record. The index curve as a
# flat hazard with 40% recovery; one quote per standard tranche as (attach,
# detach, running coupon, upfront); a 50 million pool; and five fictional
# constituents of equal weight whose hazards average a little under the
# index's own.
FAMILY = hlx.credit.CreditIndexFamily.CdxNaIg
HAZARD, RECOVERY = 0.0095, 0.40
QUOTES = [(0.00, 0.03, 0.0500, 0.3000), (0.03, 0.07, 0.0100, 0.0700), (0.07, 0.15, 0.0100, -0.0075)]
POOL = 50_000_000.0
BESPOKE = (0.05, 0.08)
CONSTITUENTS = {"ALDERWOOD": 0.0055, "BRAMBLE": 0.0075, "CEDARLINE": 0.0090, "DUNMORE": 0.0105, "EASTFIELD": 0.0125}
WEIGHT = 1.0 / len(CONSTITUENTS)
NOTIONAL = 25_000_000.0

series = hlx.credit.on_the_run(FAMILY, MARKET_DATE)
identity = f"{FAMILY}.{series}v1"


def tranche(attach, detach, spread, upfront=0.0):
    """Five years of protection on the attach-detach slice of the pool."""
    return hlx.products.cdo_tranche(
        FAMILY, MARKET_DATE, series, "5Y", pool_notional=POOL, attach=attach, detach=detach, coupon=spread, upfront=upfront
    )


# --- 1. Mark the rates curve and the index curve ----------------------------------
# Tranche premium and loss payments discount on USD SOFR OIS. The pool's names
# default, on average, at the index curve's hazard, pinned under the series'
# identity; what the market does not yet hold is how together they default.
index_curve = hlx.curves.SurvivalCurve.flat_hazard(MARKET_DATE, HAZARD)
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_credit_curve(identity, index_curve, recovery=RECOVERY)
)
print(f"{identity}: hazard {HAZARD:.2%}, recovery {RECOVERY:.0%}")
try:
    tranche(0.00, 0.03, 0.0500).npv(market)
except hlx.HelixError as refused:
    print("no skew yet:", refused)
else:
    raise AssertionError("a tranche needs a base correlation")

# --- 2. Calibrate base correlation to the tranche quotes ---------------------------
# Each quote is a tranche carrying its coupon and upfront, worth nothing at
# the right correlation. Equity fixes the 3% correlation alone; 3-7% is the
# 0-7% tranche less the equity just solved, so it fixes the 7% correlation;
# and so on up. The correlations rise with detachment: the skew. One flat
# correlation cannot match all three prices, because the market pays more for
# senior protection than a Gaussian copula at the equity's correlation would.
quoted = [tranche(*quote) for quote in QUOTES]
calibrated = hlx.calibration.base_correlation(market.curve("discount(USD)"), index_curve, quoted, recovery=RECOVERY)
skew = calibrated.curve()
rhos = [skew.correlation(detach) for _, detach, _, _ in QUOTES]
for (attach, detach, coupon, upfront), rho in zip(QUOTES, rhos):
    print(f"  {attach:3.0%}-{detach:3.0%}  {coupon * 1e4:.0f}bp + {upfront * 100:.2f}% upfront  correlation at {detach:.0%}: {rho:.4f}")
assert all(0.0 < low < high < 1.0 for low, high in zip(rhos, rhos[1:])), "the skew rises with detachment"

# --- 3. Reprice the quotes on the calibrated market ---------------------------------
# The skew is pinned under the series' identity, where a tranche on this
# series finds it. The round trip: each quoted tranche is worth nothing, and
# the upfront that makes its coupon fair, the value of the same tranche with
# no upfront over its notional, is the quote.
market = market.with_base_correlation(identity, skew)
assert market.base_correlation(identity).correlation(0.07) == rhos[1]
for (attach, detach, coupon, upfront), contract in zip(QUOTES, quoted):
    fair = tranche(attach, detach, coupon).npv(market) / (POOL * (detach - attach))
    print(f"  {attach:3.0%}-{detach:3.0%}  quoted {upfront * 100:.4f}%  repriced {fair * 100:.4f}%")
    assert abs(fair - upfront) < 1e-9 and abs(contract.npv(market)) < 1e-6 * POOL

# --- 4. A bespoke tranche between the pillars ----------------------------------------
# A 5-8% tranche is not quoted. It is the 0-8% base tranche less the 0-5%,
# each at a correlation read off the skew between pillars. It sits inside the
# 3-15% band, so its par spread lies between those of the two quoted
# tranches it straddles.
low, high = BESPOKE
pars = [tranche(a, d, 0.0100).par_spread(market) for a, d in [(0.03, 0.07), BESPOKE, (0.07, 0.15)]]
print(f"correlation at {low:.0%} {skew.correlation(low):.4f}, at {high:.0%} {skew.correlation(high):.4f}")
print(f"par spreads: 3-7% {pars[0] * 1e4:.2f}bp, 5-8% {pars[1] * 1e4:.2f}bp, 7-15% {pars[2] * 1e4:.2f}bp")
assert rhos[0] < skew.correlation(low) < rhos[1] < skew.correlation(high) < rhos[2]
assert pars[0] > pars[1] > pars[2] > 0.0

# --- 5. Expected loss across the capital structure -----------------------------------
# At maturity the pool's expected loss is the default probability times the
# loss given default, whatever the correlation. Correlation only decides who
# bears it: each tranche's share is the difference of two base tranches'
# expected losses. The four shares add up to the pool's, and the bespoke
# tranche's loss per unit of thickness lies between its neighbours'.
maturity = hlx.credit.series_maturity(FAMILY, series, "5Y")
pd, lgd = 1.0 - index_curve.survival(maturity), 1.0 - RECOVERY


def base_loss(detach):
    """The expected loss of the 0-to-detach tranche, as a fraction of the pool."""
    return hlx.credit.expected_tranche_loss(pd, lgd, 0.0, detach, skew.correlation(detach)) if detach > 0.0 else 0.0


shares = [base_loss(d) - base_loss(a) for a, d in [(0.00, 0.03), (0.03, 0.07), (0.07, 0.15), (0.15, 1.00)]]
bespoke = (base_loss(high) - base_loss(low)) / (high - low)
print(f"to {maturity}: default probability {pd:.4%}, pool expected loss {pd * lgd:.4%}")
print("  shares of the pool: " + ", ".join(f"{share:.4%}" for share in shares) + f"; sum {sum(shares):.4%}")
print(f"  5-8% loses {bespoke:.2%} of its notional; 3-7% {shares[1] / 0.04:.2%}, 7-15% {shares[2] / 0.08:.2%}")
assert abs(sum(shares) - pd * lgd) < 1e-9, "correlation moves loss around, it does not create it"
assert shares[1] / 0.04 > bespoke > shares[2] / 0.08

# --- 6. The index skew ----------------------------------------------------------------
# The index trades on its own quote, and the constituents' single-name curves
# need not add up to it: here they are tighter on average, so the replicating
# portfolio's value (the intrinsic) is less protection than the index's. The
# index skew is the hazard multiplier, one per index maturity, that scales
# every constituent until intrinsic equals the index. Factors above one say
# the index trades wide of its names, a positive basis. On the adjusted curves
# the pool reprices the index at every maturity.
for name, hazard in CONSTITUENTS.items():
    market = market.with_credit_curve(
        f"{name}/SeniorUnSec/XR14/USD", hlx.curves.SurvivalCurve.flat_hazard(MARKET_DATE, hazard), RECOVERY
    )
weights = [(name, WEIGHT) for name in CONSTITUENTS]
indices = [
    hlx.products.index_credit_default_swap(FAMILY, MARKET_DATE, series, tenor, notional=NOTIONAL)
    for tenor in ("3Y", "5Y", "7Y")
]
index_skew = hlx.credit.index_skew(indices, weights, market)
adjusted = index_skew.adjusted_market(market, weights)
for index, (pillar, factor) in zip(indices, index_skew.segments()):
    intrinsic = hlx.credit.index_intrinsic(index, weights, market)
    before, spread = intrinsic.npv, intrinsic.spread
    after = hlx.credit.index_intrinsic(index, weights, adjusted).npv
    basis = index.par_spread(market) - spread
    print(f"  to {pillar}: factor {factor:.4f}, basis {basis * 1e4:+.2f}bp, index {index.npv(market):,.2f}, intrinsic {before:,.2f} -> {after:,.2f}")
    assert factor > 1.0 and basis > 0.0 and before < index.npv(market)
    assert abs(after - index.npv(market)) < 1e-3
