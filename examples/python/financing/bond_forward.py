"""A bond forward: a bond bought today for delivery later, financed by repo, in seven steps.

What it is
    A bond forward fixes today the price at which a bond changes hands on a
    later date. It is how a desk locks in a purchase it will fund later, and
    the building block behind bond futures' basis trading. Holding the bond
    from today to delivery earns its coupons and costs its financing, so the
    fair forward price is the spot price carried forward on the repo rate,
    less the coupons paid on the way: the "carry".

Convention
    Bond prices are per 100 of face; the clean price excludes accrued
    interest, the dirty (invoice) price includes it. The forward is carried on
    the repo curve the bond finances on (here general collateral, a spread
    under SOFR), money-market simple interest on Act/360. A coupon paid before
    delivery goes to whoever holds the bond then, so it is taken out of the
    forward, financed to delivery at the repo rate. The forward contract pays
    notional x (forward price - strike) / 100 at delivery, discounted on the
    SOFR OIS curve; the strike is clean unless the contract says dirty.

What it shows
    1. the rates curve;
    2. the GC repo curve the bond finances on;
    3. spot and forward: positive carry puts the forward below spot;
    4. the forward by hand, from the spot and the coupons financed on repo;
    5. a forward at the forward price is worth nothing, one point above costs a point;
    6. buyer and seller, a dirty strike, and the payoff row;
    7. dearer financing raises the forward price.

Market
    `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared `market` module.
    The GC repo spread and the bond and forward terms are made-up data for
    illustration, not a market record.

Run (from examples/python)
    python -m financing.bond_forward
    cargo run -p helixio-examples --example financing-bond_forward
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

# Made-up data for illustration, not a market record. GC repo 12bp under SOFR
# out to a year; a 4.5% semiannual note maturing May 2035; a forward for
# delivery on 1 June 2027 on 10 million of face.
GC_SPREAD = [(dt.date(2027, 11, 2), -0.0012)]
DELIVERY = dt.date(2027, 6, 1)
NOTIONAL = 10_000_000.0
COUPONS_BEFORE_DELIVERY = [dt.date(2026, 11, 15), dt.date(2027, 5, 15)]


def financed(spread):
    """The rates with GC repo `spread` under SOFR."""
    return rates.with_repo_spread("USGC", hlx.curves.RepoSpreadCurve(MARKET_DATE, spread), "discount(USD)")


def forward_on(strike, **terms):
    """A forward on the note for delivery on 1 June, financed on GC."""
    return hlx.products.bond_forward(
        bond, notional=NOTIONAL, strike=strike, forward_date=DELIVERY, settlement_date=DELIVERY, repo_key="USGC",
        **terms,
    )


# --- 1. Mark the rates curve ---------------------------------------------------
# The bond's flows and the forward's payoff discount on USD SOFR OIS.
rates = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
)
print("rates:", rates.contents()[:2])

# --- 2. The repo curve -------------------------------------------------------------
# The cost of holding the bond is what it costs to finance it: GC repo, marked
# as a simple spread under SOFR.
market = financed(GC_SPREAD)
print(f"GC repo discount to delivery {market.repo_discount('USGC', DELIVERY):.8f}")

# --- 3. Spot and forward ---------------------------------------------------------------
# Today's price is the forward to today. To 1 June the bond earns 4.5% a year
# and costs about 3.7% to finance: positive carry, so the forward clean price
# sits below the spot clean price. Dirty prices also lose the two coupons the
# holder collects on the way.
bond = hlx.products.fixed_rate_bond(
    "USD", dt.date(2025, 5, 15), dt.date(2035, 5, 15), coupon=0.045, frequency=hlx.dates.Frequency.SemiAnnual, day_count=hlx.dates.DayCountFraction.ActActIcma
)
spot_clean = hlx.bonds.forward_price(bond, market, MARKET_DATE, hlx.bonds.PriceBasis.Clean, repo_key="USGC")
spot_dirty = hlx.bonds.forward_price(bond, market, MARKET_DATE, hlx.bonds.PriceBasis.Dirty, repo_key="USGC")
forward = hlx.bonds.forward_price(bond, market, DELIVERY, hlx.bonds.PriceBasis.Clean, repo_key="USGC")
forward_dirty = hlx.bonds.forward_price(bond, market, DELIVERY, hlx.bonds.PriceBasis.Dirty, repo_key="USGC")
print(f"spot {spot_clean:.6f} clean, {spot_dirty:.6f} dirty; forward {forward:.6f} clean, {forward_dirty:.6f} dirty")
assert forward < spot_clean, "positive carry"
assert abs(spot_dirty - spot_clean - bond.accrued(MARKET_DATE)) < 1e-9, "dirty is clean plus accrued"

# Alternatively, remove coupons using the CSA curve while financing delivery at repo.
csa_clean = hlx.bonds.forward_price(
    bond, market, DELIVERY, hlx.bonds.PriceBasis.Clean, repo_key="USGC", coupon_discounting=hlx.bonds.CouponDiscounting.Csa
)
csa_trade = forward_on(csa_clean, coupon_discounting=hlx.bonds.CouponDiscounting.Csa)
assert abs(csa_trade.npv(market)) < 1e-6
print(f"forward clean with CSA coupon discounting {csa_clean:.6f}")

# --- 4. The forward by hand -----------------------------------------------------------
# Buy the bond today at its dirty price and finance it on repo; the coupons it
# pays before delivery repay part of the financing on their dates. What is
# still owed at delivery, the spot less the coupons, each at its repo
# discount, all grown to delivery at repo, is the forward dirty price.
coupon = 100.0 * 0.045 / 2.0
paid_away = sum(coupon * market.repo_discount("USGC", day) for day in COUPONS_BEFORE_DELIVERY)
by_hand = (spot_dirty - paid_away) / market.repo_discount("USGC", DELIVERY)
print(f"forward dirty by hand {by_hand:.6f}")
assert abs(by_hand - forward_dirty) < 1e-9

# --- 5. Struck at the forward, and a point above ---------------------------------------
# The buyer of a forward struck at the forward price pays exactly what the bond
# will be worth: the contract is worth nothing. Struck one point higher, the
# buyer overpays one point on 10 million of face, 100,000 at delivery,
# discounted to today.
at_market = forward_on(forward).npv(market)
above = forward_on(forward + 1.0).npv(market)
point = NOTIONAL / 100.0 * market.discount_factor("USD", DELIVERY)
print(f"at the forward {at_market:.6f}; one point above {above:,.2f}, by hand {-point:,.2f}")
assert abs(at_market) < 1e-6
assert abs(above + point) < 1e-6

# --- 6. Buyer, seller, a dirty strike and the payoff row ---------------------------------
# The seller holds the buyer's value with the sign turned. A strike quoted
# dirty, struck at the forward dirty price, is the same contract and worth
# nothing too. The cashflow table holds the one payoff at delivery, worth the
# contract's value.
seller = forward_on(forward + 1.0, position="short").npv(market)
dirty = forward_on(forward_dirty, strike_basis="dirty").npv(market)
table = forward_on(forward + 1.0).cashflow_records(market)
print(table)
rows = table.to_dict()
assert seller == -above
assert abs(dirty) < 1e-6
assert rows["kind"] == ["ForwardPayoff"] and abs(rows["pv"][0] - above) < 1e-6

# --- 7. Dearer financing ---------------------------------------------------------------
# Repo 50bp dearer (GC 38bp over SOFR) costs the holder more to carry the
# bond, so the forward price rises: the buyer must pay more later for having
# left the financing to the seller. The forward bought at the old price is now
# worth something to its buyer.
dear = financed([(day, spread + 0.0050) for day, spread in GC_SPREAD])
dearer = hlx.bonds.forward_price(bond, dear, DELIVERY, hlx.bonds.PriceBasis.Clean, repo_key="USGC")
print(f"forward at GC+50bp {dearer:.6f}; the old contract now {forward_on(forward).npv(dear):,.2f}")
assert dearer > forward
assert forward_on(forward).npv(dear) > 0.0
