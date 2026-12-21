"""A ten-year US Treasury-style note at the 2 November 2026 close, in nine steps.

What it is
    A fixed-rate bullet bond: it pays a fixed coupon twice a year and returns
    its face at maturity. A bond desk quotes it, risks it, measures it against
    the swap curve and against an issuer's credit, and sets it beside its
    callable and zero-coupon cousins.

Convention
    A US Treasury note pays semi-annually on ACT/ACT ICMA (each coupon is half
    the annual rate; accrued interest is the coupon times the days elapsed over
    the days in the period) and settles T+1. It is quoted on a clean price, the
    cash price less accrued, and a street yield compounded semi-annually; the
    buyer pays the dirty price, clean plus accrued.

What it shows
    1. the quote both ways: clean, accrued, dirty, and the yield behind them;
    2. the yield risk: durations, convexity and DV01 from one pricing pass;
    3. the flows the yield discounts, and the price rebuilt from them by hand;
    4. one price under each yield convention, and the compounding identities;
    5. trading ex-dividend, and the negative accrued it produces;
    6. the z-spread over the SOFR curve, and a pin that leaves none;
    7. the bond tagged to an issuer, valued off its survival curve;
    8. the bullet as an instrument, and a callable built on the same bond;
    9. a zero-coupon bill beside it, quoted three ways.

Limitations
    No US Treasury bill calculation method is registered, so step 9 books a
    French BTF (calculation code 108), quoted on the same discount basis. US
    Treasuries do not trade ex-dividend; step 5 applies a gilt-style rule to
    show what one does.

Market
    `USD_SOFR_CLOSE` (made-up par closes) from the shared `market` module. The
    bond's terms, its clean price, the call schedule, the hazard rate, the
    Hull-White parameters and the bill are made up for illustration, not a
    market record.

Run (from examples/python)
    python -m bonds.fixed_rate_bond
    cargo run -p helixio-examples --example bonds-fixed_rate_bond
"""

import datetime as dt
import math

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: a 4.125% note of 15
# August 2036, issued 15 August 2026, quoted 101.25 clean at the close.
ISSUE = dt.date(2026, 8, 15)
MATURITY = dt.date(2036, 8, 15)
COUPON = 0.04125
CLEAN_QUOTE = 101.25
SETTLEMENT = dt.date(2026, 11, 3)  # T+1, the Treasury convention
PERIOD_START, PERIOD_END = dt.date(2026, 8, 15), dt.date(2027, 2, 15)
ISSUER = "UST/SeniorUnSec/XR14/USD"
HAZARD, RECOVERY = 0.004, 0.40
CALLS = [(dt.date(2031, 8, 15), 100.0), (dt.date(2033, 8, 15), 100.0)]
HULL_WHITE = (0.03, 0.010)  # mean reversion, normal volatility

bond = hlx.products.fixed_rate_bond(
    "USD", ISSUE, MATURITY, coupon=COUPON, frequency=hlx.dates.Frequency.SemiAnnual, day_count=hlx.dates.DayCountFraction.ActActIcma
)

# --- 1. The quote both ways ----------------------------------------------------
# The screen shows a clean price; the cash that changes hands is the dirty
# price, because the buyer pays the seller the coupon earned since the last
# payment date. Under ACT/ACT ICMA that accrued is half the coupon times the
# days elapsed over the days in the period. The street yield is the one rate
# that discounts every remaining flow back to the dirty price, compounded
# semi-annually; it and the price are inverses, and price falls as yield rises.
accrued = bond.accrued(SETTLEMENT)
dirty = CLEAN_QUOTE + accrued
street = bond.yield_(CLEAN_QUOTE, SETTLEMENT, hlx.bonds.PriceBasis.Clean, hlx.bonds.YieldConvention.UsStreet)
print(f"4.125% Aug-2036: clean {CLEAN_QUOTE:.4f} + accrued {accrued:.6f} = dirty {dirty:.6f}; yield {street:.5%}")
by_days = 100 * COUPON / 2 * (SETTLEMENT - PERIOD_START).days / (PERIOD_END - PERIOD_START).days
assert abs(accrued - by_days) < 1e-12, "accrued is the coupon over the days elapsed"
assert abs(bond.price(street, SETTLEMENT, hlx.bonds.PriceBasis.Clean, hlx.bonds.YieldConvention.UsStreet) - CLEAN_QUOTE) < 1e-10, "the quote inverts"
assert abs(bond.price(street, SETTLEMENT, hlx.bonds.PriceBasis.Dirty, hlx.bonds.YieldConvention.UsStreet) - dirty) < 1e-10, "dirty is clean plus accrued"
assert bond.price(street + 0.0001, SETTLEMENT, hlx.bonds.PriceBasis.Clean, hlx.bonds.YieldConvention.UsStreet) < CLEAN_QUOTE, "price falls as yield rises"
assert (street < COUPON) == (CLEAN_QUOTE > 100), "a premium bond yields below its coupon"

# --- 2. The yield risk ---------------------------------------------------------
# One pricing pass gives the dirty price and its first two derivatives in
# yield. Modified duration is the first over the price (the percentage move for
# a unit of yield); Macaulay is the PV-weighted mean time of the flows, one
# half-year compounding period longer than modified; convexity is the second
# derivative over price; DV01 is the price change for one basis point per 100
# face. Each is checked against a bump of the yield by a basis point.
moments = bond.yield_moments(street, SETTLEMENT, hlx.bonds.YieldConvention.UsStreet)
modified = bond.modified_duration(street, SETTLEMENT, "ust")
macaulay = bond.macaulay_duration(street, SETTLEMENT, "ust")
convexity = bond.convexity(street, SETTLEMENT, "ust")
dv01 = bond.dv01(street, SETTLEMENT, "ust")
print(f"modified {modified:.4f}, Macaulay {macaulay:.4f}, convexity {convexity:.2f}, DV01 {dv01:.5f} per 100")
assert modified == moments.modified_duration() and abs(moments.convexity() - convexity) < 1e-9
assert abs(macaulay - modified * (1 + street / 2)) < 1e-12, "Macaulay is modified over one period"
h = 0.0001
up, down = (bond.price(street + s, SETTLEMENT, hlx.bonds.PriceBasis.Dirty, hlx.bonds.YieldConvention.UsStreet) for s in (h, -h))
assert abs(dv01 - (down - up) / 2) < 1e-7, "DV01 is the one-basis-point bump"
assert abs(modified - (down - up) / (2 * h) / dirty) < 1e-5
assert abs(convexity - (up - 2 * dirty + down) / (h * h) / dirty) < 1e-2

# --- 3. The flows the yield discounts --------------------------------------------
# Every flow after settlement, as the yield sees it: the time to it in years,
# counted in coupon periods, and its amount per 100 face; the last carries the
# redemption. Discounting each at (1 + y/2) per half-year and summing is the
# dirty price, and the PV-weighted mean of the times is the Macaulay duration.
table = bond.flows(SETTLEMENT)
print(table)
rows = table.to_dict()
flows = list(zip(rows["time"], rows["amount"]))
by_hand = sum(amount * (1 + street / 2) ** (-2 * t) for t, amount in flows)
mean_time = sum(t * amount * (1 + street / 2) ** (-2 * t) for t, amount in flows) / by_hand
assert abs(by_hand - dirty) < 1e-9 * dirty, "the flows are what the yield discounts"
assert abs(hlx.bonds.pv_weighted_time(flows, street, hlx.bonds.YieldConvention.UsStreet) - macaulay) < 1e-12
assert abs(mean_time - macaulay) < 1e-9
assert abs(flows[-1][1] - (100 + 100 * COUPON / 2)) < 1e-12, "the last flow carries the face"

# --- 4. One price under each convention --------------------------------------------
# The flows and their times do not change; only the compounding the yield is
# stated in. A semi-annual bond's own convention is the street's. The rest are
# the same growth factor re-expressed: (1 + y_a) = (1 + y_s/2)^2 =
# (1 + y_q/4)^4 = exp(y_c), so the more often a yield compounds, the lower it
# reads for the same price.
names = ["default", "ust", "semiannual", "annual", "quarterly", "continuous"]
yields = {name: bond.yield_(CLEAN_QUOTE, SETTLEMENT, hlx.bonds.PriceBasis.Clean, name) for name in names}
print("  ".join(f"{name} {y:.5%}" for name, y in yields.items()))
assert yields["default"] == yields["ust"] == yields["semiannual"] == street
growth = 1 + yields["annual"]
assert yields["annual"] > yields["semiannual"] > yields["quarterly"] > yields["continuous"]
assert abs((1 + yields["semiannual"] / 2) ** 2 - growth) < 1e-12
assert abs((1 + yields["quarterly"] / 4) ** 4 - growth) < 1e-12
assert abs(math.exp(yields["continuous"]) - growth) < 1e-12

# --- 5. Trading ex-dividend --------------------------------------------------------
# Some markets (gilts, for one) close the register before a coupon: a buyer
# settling inside the ex-dividend window does not receive the next coupon, so
# the seller owes the buyer the interest from settlement to the coupon date and
# the accrued turns negative. Seven business days before the February coupon,
# the same note under such a rule:
ex_div = bond.with_ex_div(7, hlx.dates.DayType.Business)
late = dt.date(2027, 2, 10)
print(f"ex-dividend on {ex_div.ex_div_date(PERIOD_END)}; accrued on {late} {ex_div.accrued(late):.6f}")
assert ex_div.is_ex_div(late) and not bond.is_ex_div(late)
assert ex_div.forgone_coupon_date(late) == PERIOD_END
in_period = (PERIOD_END - PERIOD_START).days
assert abs(ex_div.accrued(late) - -100 * COUPON / 2 * (PERIOD_END - late).days / in_period) < 1e-12
assert ex_div.accrued(SETTLEMENT) == accrued, "outside the window nothing changes"

# --- 6. The z-spread over the SOFR curve ---------------------------------------------
# A curve prices each flow at its own discount factor rather than one yield.
# The z-spread is the flat spread over the curve's zero rates that reprices the
# quote: the bond's value relative to swaps, in one number. Pinned as the
# bond's own security spread, it leaves nothing to explain. The Hull-White
# parameters are for the callable in step 8.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_hull_white("USD", *HULL_WHITE)
)
z = hlx.bonds.z_spread(bond, market, CLEAN_QUOTE, "clean")
on_curve = bond.instrument().npv(market)
pinned = market.with_security_spread("UST-2036", hlx.curves.SpreadCurve.flat(MARKET_DATE, z))
print(f"\noff the SOFR curve: dirty {on_curve:.6f}; z-spread of the quote {z * 1e4:+.2f}bp")
assert abs(hlx.bonds.z_spread(bond, pinned, CLEAN_QUOTE, "clean", security_spread="UST-2036")) < 1e-10
assert (z > 0) == (on_curve > dirty), "a bond cheaper than the curve trades at a positive spread"

# --- 7. Tagged to its issuer ----------------------------------------------------------
# Tagged to an issuer, the bullet is valued risky: each flow is weighted by the
# probability the issuer survives to pay it, with recovery of a fraction of
# face on default. With no hazard it is the curve price; any hazard lowers it.
def on_hazard(hazard):
    survival = hlx.curves.SurvivalCurve.flat_hazard(MARKET_DATE, hazard)
    return market.with_credit_curve(ISSUER, survival, RECOVERY)


tagged = bond.issued_by(ISSUER)
risky, riskless = tagged.npv(on_hazard(HAZARD)), tagged.npv(on_hazard(0.0))
print(f"tagged to {ISSUER}: {risky:.6f} at {HAZARD:.2%} hazard, {riskless:.6f} at none")
assert abs(riskless - on_curve) < 1e-9 and risky < riskless, "credit risk costs value"

# --- 8. The bullet, and a callable on the same bond ----------------------------------------
# A bond books itself: its instrument is the callable with no calls, and values
# exactly as that does. With two par calls the issuer holds an option, so the
# callable is worth less to the holder. Its option-adjusted spread is the
# spread over the curve, on a Hull-White lattice, that reprices the quote; the
# yield to worst is the lowest yield across the call dates and maturity; the
# effective duration is the lattice's own rate sensitivity.
book = hlx.Book().add("UST-2036", bond.instrument(), 1.0)
book.attach_market(market)
assert book.npv() == hlx.products.callable_bond(bond, []).npv(market), "one bullet, one value"
callable_bond = hlx.products.callable_bond(bond, [{"date": d, "price": px, "kind": "call"} for d, px in CALLS])
assert callable_bond.npv(market) < book.npv(), "the issuer's option costs the holder"
oas = hlx.bonds.callable_oas(callable_bond, market, CLEAN_QUOTE)
assert abs(hlx.bonds.clean_price_at_oas(callable_bond, market, oas) - CLEAN_QUOTE) < 1e-8, "the OAS reprices"
worst_date, worst = hlx.bonds.yield_to_worst(callable_bond, dirty, SETTLEMENT, "ust")
to_maturity = hlx.bonds.yield_to_maturity_scenario(callable_bond, dirty, SETTLEMENT, hlx.bonds.YieldConvention.UsStreet)
risk = hlx.bonds.effective_risk(callable_bond, market, oas)
duration = risk.effective_duration()
print(f"callable: OAS {oas * 1e4:+.2f}bp, worst {worst:.4%} to {worst_date}, effective duration {duration:.4f}")
assert worst <= to_maturity + 1e-12, "the worst is never above the maturity scenario"
assert 0 < duration < modified, "the call shortens the bond"

# --- 9. A zero-coupon bill beside it -------------------------------------------------------
# A bill pays only its face, so it is quoted on a discount yield taken on the
# face, a money-market yield taken on the price, and a bond-equivalent yield
# that sets it beside a coupon note. The price is below face, so the same
# dollar discount is a larger rate on the price than on the face.
bill = hlx.products.zero_coupon_bond(
    "EUR", 108, MARKET_DATE, dt.date(2027, 5, 5), face=1_000_000.0, discount_yield=0.0231
)
quotes = hlx.bonds.zero_coupon_quotes(bill)
price, discount_yield, money_market, bond_equivalent = quotes.unit_price, quotes.discount_yield, quotes.money_market_yield, quotes.bond_equivalent_yield
print(f"\nbill: price {price:.6f}, discount {discount_yield:.4%}, money-market {money_market:.4%}, BEY {bond_equivalent:.4%}")
assert 0 < price < 1 and discount_yield < money_market, "the discount is on the face, the money-market yield on the price"
