"""An index credit default swap: protection on a whole basket of names, in seven steps.

What it is
    A credit index (CDX North America Investment Grade here) is a basket of
    names traded as one contract: the buyer pays a fixed running coupon on the
    notional and is paid, name by name, the loss on each name's weight as it
    defaults. It is the most liquid credit instrument there is, the market's
    way to buy or sell credit risk in bulk, and the hedge every single-name and
    tranche book is quoted against.

Convention
    A new series is launched ("rolls") every six months, on 20 March and 20
    September; the newest is "on the run" and carries the liquidity. A series'
    five-year contract matures on the 20 June or 20 December five years and
    three months after its roll. CDX IG pays a fixed 100bp coupon quarterly on
    the IMM dates, Act/360, so a trade's value at the market spread changes
    hands upfront, exactly as a single name's does. The index is valued on its
    own curve, marked from the index's own quote, under the identity FAMILY.
    SERIESvVERSION; a credit event removes the name and re-versions the series
    (v1 becomes v2), the remaining notional scaled by the index factor.

What it shows
    1. the rates curve the index sits on;
    2. the on-the-run series, its roll and its maturity;
    3. the contract on the index's own curve: value, par spread, upfront;
    4. buyer and seller are mirrors, and the value scales with the index factor;
    5. intrinsic value and basis against the constituents;
    6. a credit event: what settles, and the re-versioned series;
    7. index CS01, against a bump of the index curve.

Limitations
    Partial in this release: constituent reference data and the index's loss
    schedule are not modelled (the constituents and weights below are stated
    by hand), beyond the series roll dates. Index options are booked as a CDS
    option of the Index style (see `credit.cds_option`).

Market
    `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared `market` module.
    The index hazard, the five constituents and their hazards, the recovery
    and the credit event below are made-up data for illustration, not a market
    record; the constituents are fictional, a toy stand-in for the 125 names
    of the real index.

Run (from examples/python)
    python -m credit.index_cds
    cargo run -p helixio-examples --example credit-index_cds
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

# Made-up data for illustration, not a market record. The index curve as a
# flat hazard (about 57bp of par spread at 40% recovery), five fictional
# constituents of equal weight around it, and a credit event on one of them
# settled at a 30% auction recovery.
FAMILY = hlx.credit.CreditIndexFamily.CdxNaIg
INDEX_HAZARD, RECOVERY = 0.0095, 0.40
CONSTITUENTS = {"ALDERWOOD": 0.0060, "BRAMBLE": 0.0080, "CEDARLINE": 0.0095, "DUNMORE": 0.0110, "EASTFIELD": 0.0130}
WEIGHT = 1.0 / len(CONSTITUENTS)
DEFAULTED, AUCTION, EVENT = "DUNMORE", 0.30, dt.date(2026, 11, 18)
NOTIONAL = 25_000_000.0
COUPON = 0.0100

# --- 1. Mark the rates curve ---------------------------------------------------
# The index's premium and default payments discount on USD SOFR OIS, as any
# cleared USD credit contract does.
rates = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
)
print("rates:", rates.contents()[:2])

# --- 2. The series on the run ---------------------------------------------------
# On 2 November the newest series is the one that rolled on 20 September. Its
# five-year contract matures on 20 December five years and three months later;
# the next series rolls on 20 March and will take the run from it.
series = hlx.credit.on_the_run(FAMILY, MARKET_DATE)
rolled = hlx.credit.series_roll(FAMILY, series)
maturity = hlx.credit.series_maturity(FAMILY, series, "5Y")
print(f"{FAMILY} series {series}: rolled {rolled}, 5Y matures {maturity}")
assert rolled <= MARKET_DATE < hlx.credit.series_roll(FAMILY, series + 1)
assert maturity == dt.date(rolled.year + 5, rolled.month + 3, 20)

# --- 3. The contract on the index's own curve -----------------------------------
# The index curve is marked from the index's own quote and pinned under the
# series' identity, version 1 while every name survives. The buyer pays the
# fixed 100bp for protection the curve prices near hazard x (1 - recovery);
# the shortfall, paid to the buyer at settlement, is the upfront.
identity = f"{FAMILY}.{series}v1"
market = rates.with_credit_curve(
    identity, hlx.curves.SurvivalCurve.flat_hazard(MARKET_DATE, INDEX_HAZARD), recovery=RECOVERY
)
index = hlx.products.index_credit_default_swap(FAMILY, MARKET_DATE, series, "5Y", notional=NOTIONAL)
npv, par = index.npv(market), index.par_spread(market)
print(f"{identity}: value to the buyer {npv:,.2f}, par spread {par * 1e4:.2f}bp")
assert abs(par - INDEX_HAZARD * (1.0 - RECOVERY)) < 0.0005
assert (npv < 0.0) == (par < COUPON), "paying above par costs the buyer"

# --- 4. Buyer, seller and the index factor ---------------------------------------
# The seller is the buyer's mirror. A series that has already lost names trades
# on its remaining notional, the original times the index factor, and its value
# scales with it.
seller = hlx.products.index_credit_default_swap(
    FAMILY, MARKET_DATE, series, "5Y", notional=NOTIONAL, side=hlx.credit.ProtectionSide.Seller
)
factored = hlx.products.index_credit_default_swap(
    FAMILY, MARKET_DATE, series, "5Y", notional=NOTIONAL, index_factor=0.8
)
print(f"seller {seller.npv(market):,.2f}  at an index factor of 0.8 {factored.npv(market):,.2f}")
assert seller.npv(market) == -npv
assert abs(factored.npv(market) - 0.8 * npv) < 1e-6

# --- 5. Intrinsic value and the basis --------------------------------------------
# The index can be replicated by single-name contracts on its constituents,
# each at its weight. That portfolio's value is the index's intrinsic value,
# and its spread the intrinsic spread; the gap to the index's own quote is the
# index basis, which arbitrage keeps small but never quite closes. When every
# name sits on the index's own hazard, the replication is exact.
uniform = rates
for name in CONSTITUENTS:
    uniform = uniform.with_credit_curve(
        f"{name}/SeniorUnSec/XR14/USD", hlx.curves.SurvivalCurve.flat_hazard(MARKET_DATE, INDEX_HAZARD), RECOVERY
    )
uniform = uniform.with_credit_curve(
    identity, hlx.curves.SurvivalCurve.flat_hazard(MARKET_DATE, INDEX_HAZARD), recovery=RECOVERY
)
weights = [(name, WEIGHT) for name in CONSTITUENTS]
same_value = hlx.credit.index_intrinsic(index, weights, uniform).npv
assert abs(same_value - index.npv(uniform)) < 1e-6, "no dispersion, no basis"
for name, hazard in CONSTITUENTS.items():
    market = market.with_credit_curve(
        f"{name}/SeniorUnSec/XR14/USD", hlx.curves.SurvivalCurve.flat_hazard(MARKET_DATE, hazard), RECOVERY
    )
intrinsic_read = hlx.credit.index_intrinsic(index, weights, market)
intrinsic, intrinsic_spread = intrinsic_read.npv, intrinsic_read.spread
basis = par - intrinsic_spread
print(f"intrinsic {intrinsic:,.2f} at {intrinsic_spread * 1e4:.2f}bp; basis {basis * 1e4:+.2f}bp")
assert (intrinsic - npv) * basis < 0.0, "a wider intrinsic spread is more protection for the buyer"

# --- 6. A credit event ------------------------------------------------------------
# Dunmore defaults on 18 November and the auction fixes its recovery at 30%.
# The protection on its weight settles at once, notional x weight x (1 -
# recovery), less the premium the buyer accrued on that weight since the last
# coupon. The series carries on without it as version 2, the remaining names'
# notional on the same coupon: on the same index curve it is worth exactly the
# surviving weight's share of the original contract.
version2, settled = hlx.credit.after_credit_event(index, DEFAULTED, WEIGHT, AUCTION, EVENT)
print(settled)
assert abs(settled.protection() - NOTIONAL * WEIGHT * (1.0 - AUCTION)) < 1e-6, "the loss on the defaulted weight"
assert settled.accrued() < 0.0, "the buyer owes the premium accrued on the weight"
try:
    version2.npv(market)
except hlx.HelixError as refused:
    assert f"{FAMILY}.{series}v2" in str(refused), "version 2 reads a curve of its own"
else:
    raise AssertionError("a re-versioned series must read its own curve")
after = market.with_credit_curve(
    f"{FAMILY}.{series}v2", hlx.curves.SurvivalCurve.flat_hazard(MARKET_DATE, INDEX_HAZARD), recovery=RECOVERY
)
print(f"version 2 on the same curve {version2.npv(after):,.2f}")
assert abs(version2.npv(after) - (1.0 - WEIGHT) * npv) < 1e-6

# --- 7. Index CS01 ------------------------------------------------------------------
# One basis point more hazard on the index curve; the protection buyer gains.
# The book's CS01 and the bump agree to first order.
book = hlx.Book().add("CDX-5Y-BUY", index, 1.0)
book.attach_market(market)
report = book.report([hlx.risk.NPV, hlx.risk.credit.CS01])
print(report)
cs01 = report.where(measure="CS01").one("value")
pnl = book.under(hlx.Scenario("+1bp").shift(f"credit({identity})", 0.0001)).npv() - book.npv()
print(f"CS01 {cs01:,.2f} against the bump {pnl:,.2f}")
assert cs01 > 0.0 and abs(pnl - cs01) < 0.01 * cs01
