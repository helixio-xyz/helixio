"""A credit-linked swap: legs whose cash depends on a name surviving, in eight steps.

What it is
    A credit-linked swap is a swap some of whose legs are tied to a reference
    entity: a leg may pay whatever happens, pay only while the entity
    survives, pay on its default, or pay the recovery. Banks use them to wrap
    a name's credit into a bespoke swap: an investor receives an enhanced
    coupon that stops on default, and the notional at risk is settled as
    protection would be. Every leg carries a role, and the role decides how
    the name's survival curve enters its value.

Convention
    Four roles. Independent: discounted as an ordinary leg. Contingent: each
    payment weighted by the chance the name survives to it, with the coupon
    accrued to the default settled by a stated rule (halfway, proportional or
    none). Default: each amount paid on a default in its period, times the
    loss given default (1 - R). Recovery: the same amount times R. A default
    payment is made at the default, at the end of the period, or at maturity,
    as the confirmation states. Recovery is the market's for the name unless
    the contract fixes it.

What it shows
    1. the rates curve;
    2. the reference name;
    3. the legs: annual fixed coupons and the notional at maturity;
    4. independent and contingent: credit lowers only the contingent leg;
    5. the coupon accrued to a default, settled or not;
    6. the default role is CDS protection; default plus recovery ignores R;
    7. paying the default later is worth less;
    8. the swap of several legs is the sum of its legs, and the payer the mirror.

Market
    `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared `market` module.
    The name's hazard and recovery and the swap's terms are made-up data for
    illustration, not a market record; the reference entity is fictional.

Run (from examples/python)
    python -m credit.credit_linked_swap
    cargo run -p helixio-examples --example credit-credit_linked_swap
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

# Made-up data for illustration, not a market record. A fictional shipping
# group, Meridian Lines, on a flat 2% hazard with 40% recovery, and a five-year
# swap on 10 million: 4.75% annual coupons, 30/360, paid each 20 December.
MERIDIAN = "MERIDIAN/SeniorUnSec/XR14/USD"
HAZARD, RECOVERY = 0.020, 0.40
NOTIONAL, RATE = 10_000_000.0, 0.0475
DATES = [dt.date(2026, 12, 21)] + [dt.date(2026 + i, 12, 20) for i in range(1, 6)]


def name_on(hazard, recovery=RECOVERY):
    """The rates market with Meridian on a flat `hazard`."""
    return rates.with_credit_curve(MERIDIAN, hlx.curves.SurvivalCurve.flat_hazard(MARKET_DATE, hazard), recovery)


def swap(legs, **terms):
    """A credit-linked swap on Meridian paying `legs`, each a (leg, role) pair."""
    return hlx.products.credit_linked_swap(MERIDIAN, "USD", legs, **terms)


# --- 1. Mark the rates curve ---------------------------------------------------
# Every leg, whatever its role, discounts on USD SOFR OIS.
rates = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
)
print("rates:", rates.contents()[:2])

# --- 2. The reference name -------------------------------------------------------
# Meridian's survival curve, keyed by its full identity, with the recovery the
# market assumes. A second market on a zero hazard is the same name unable to
# default: the reference every credit effect is measured from.
market, riskless = name_on(HAZARD), name_on(0.0)
_, recovery = market.credit_curve(MERIDIAN)
print(f"{MERIDIAN} at a {HAZARD:.1%} hazard, recovering {recovery:.0%}")

# --- 3. The legs --------------------------------------------------------------------
# A fixed leg of five annual coupons, received, from a schedule the swap states
# date by date; and the notional as one dated amount at maturity. A leg is
# just cash on dates: what the name does to it is the role it is given below.
schedule = hlx.dates.Schedule.from_dates(DATES)
coupons = hlx.legs.fixed_rate_leg(
    schedule, schedule.dates()[1:], "USD", notional=NOTIONAL, fixed_rate=RATE, day_count=hlx.dates.DayCountFraction.Thirty360,
    direction=hlx.legs.Direction.Receive, discount="USD",
)
principal = hlx.Leg([hlx.legs.redemption("USD", DATES[-1], amount=NOTIONAL)], hlx.legs.Direction.Receive, "USD")
print(f"{len(DATES) - 1} coupons of {RATE:.2%} on {NOTIONAL:,.0f}, the notional on {DATES[-1]}")

# --- 4. Independent and contingent --------------------------------------------------
# An independent leg ignores the name: it is worth the same on any credit
# curve. A contingent leg pays each coupon only if the name survives to it, so
# credit risk lowers it; where the name cannot default, the two agree.
independent = swap([(coupons, "independent")]).npv(market)
contingent = swap([(coupons, "contingent")]).npv(market)
certain = swap([(coupons, "contingent")]).npv(riskless)
print(f"independent {independent:,.2f}  contingent {contingent:,.2f}  no default {certain:,.2f}")
assert independent == swap([(coupons, "independent")]).npv(riskless)
assert contingent < independent
assert abs(certain - independent) < 1e-6

# --- 5. The coupon accrued to a default --------------------------------------------
# A default between coupon dates interrupts a coupon. Settling its accrual to
# the default date pays part of it: half a period's worth under the halfway
# rule, the exact share under the proportional rule; settling none pays
# nothing. The halfway rule is the default for a contingent leg.
rules = {
    rule: swap([(coupons, "contingent")], accrual_on_default=rule).npv(market)
    for rule in ("halfway", "proportional", "none")
}
print("accrual to default:", {rule: round(value, 2) for rule, value in rules.items()})
assert rules["halfway"] == contingent
assert rules["none"] < rules["proportional"] and rules["none"] < rules["halfway"]
assert abs(rules["halfway"] - rules["proportional"]) < (rules["halfway"] - rules["none"]) / 10.0

# --- 6. The default and recovery roles -----------------------------------------------
# The notional in the default role pays notional x (1 - R) on a default before
# maturity: it is the protection leg of a CDS on the same dates, here one at a
# zero coupon so the premium leg is empty. In the recovery role it pays
# notional x R instead; the two together pay the notional on default whatever
# the recovery, so their sum does not move when R does.
protection = swap([(principal, "default")]).npv(market)
cds = hlx.products.credit_default_swap(MARKET_DATE, "MERIDIAN", "USD", maturity=DATES[-1], notional=NOTIONAL, coupon=0.0)
print(f"default role {protection:,.2f}  against CDS protection {cds.npv(market):,.2f}")
assert abs(protection / cds.npv(market) - 1.0) < 1e-3, "the same protection, one day longer"
low = name_on(HAZARD, 0.25)
both = swap([(principal, "default")]).npv(market) + swap([(principal, "recovery")]).npv(market)
both_low = swap([(principal, "default")]).npv(low) + swap([(principal, "recovery")]).npv(low)
print(f"default + recovery at 40% {both:,.2f}, at 25% {both_low:,.2f}")
assert abs(both - both_low) < 1e-6
assert swap([(principal, "default")]).npv(low) > protection, "less recovered, more lost"

# --- 7. When the default is paid -------------------------------------------------------
# Paid at the default, at the end of its period, or only at maturity: the same
# amount, later, so discounted more and worth less.
timing = {
    when: swap([(principal, "default")], default_payment_time=when).npv(market)
    for when in ("at_default", "at_period_end", "at_maturity")
}
print("default paid:", {when: round(value, 2) for when, value in timing.items()})
assert timing["at_default"] == protection
assert timing["at_default"] > timing["at_period_end"] >= timing["at_maturity"]

# --- 8. The whole swap ------------------------------------------------------------------
# The investor's swap: contingent coupons, and the notional at risk sold as
# protection, a default leg paid. Each role is valued on its own, so the swap
# is the sum of its single-leg swaps; the bank that is the other side holds
# every leg paid instead of received and is worth the opposite.
paid_principal = hlx.Leg([hlx.legs.redemption("USD", DATES[-1], amount=NOTIONAL)], hlx.legs.Direction.Pay, "USD")
investor = swap([(coupons, "contingent"), (paid_principal, "default")])
paid_coupons = hlx.legs.fixed_rate_leg(
    schedule, schedule.dates()[1:], "USD", notional=NOTIONAL, fixed_rate=RATE, day_count=hlx.dates.DayCountFraction.Thirty360,
    direction=hlx.legs.Direction.Pay, discount="USD",
)
bank = swap([(paid_coupons, "contingent"), (principal, "default")])
print(f"investor {investor.npv(market):,.2f}  bank {bank.npv(market):,.2f}")
assert abs(investor.npv(market) - (contingent - protection)) < 1e-6
assert abs(bank.npv(market) + investor.npv(market)) < 1e-6
