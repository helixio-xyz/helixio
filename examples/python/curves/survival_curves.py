"""A survival curve: the probability an issuer has not defaulted by a date,
in six steps.

What it is
    The curve a credit desk keeps for each name it trades: survival
    probabilities by date, which a CDS, a risky bond or a counterparty
    exposure discounts its contingent cashflows with. This example states one
    three ways, reads default probabilities off it, and files it in a market
    under a full credit identity with the recovery its quotes assume.

Convention
    Survival S(t) runs from one today and falls with time. A hazard rate h is
    the instantaneous default intensity, so a flat hazard gives
    S(t) = exp(-h t), with t on ACT/365F. Between dated pillars the curve is
    log-linear in survival, which is a flat hazard on each segment. CDS
    maturities fall on the 20th of March, June, September and December, so
    the pillars here do too. A credit identity is spelled
    ENTITY/SENIORITY/DOCCLAUSE/CCY: the same issuer's senior and subordinated
    debt, or its USD and EUR contracts, are different curves.

What it shows
    1. dated survival probabilities are returned exactly, with a flat hazard between them;
    2. one hazard rate is exp(-h t), and the credit triangle reads a spread off it;
    3. a default density is the other way in: survival is one less its integral;
    4. default probabilities over windows add up to the probability of default by the end;
    5. a risky zero coupon is the riskless factor times survival;
    6. a market files the curve under a credit identity, recovery beside it.

Market
    `USD_SOFR_CLOSE` (made-up par closes) from the shared `market` module for
    discounting. The survival marks, hazards and recovery are made up here.

Run (from examples/python)
    python -m curves.survival_curves
    cargo run -p helixio-examples --example curves-survival_curves
"""

import datetime as dt
from math import exp, log

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: a fictional issuer's
# survival to three, five and seven years (CDS dates), a flat 1.8% hazard, a
# default density rising from 1.5% to 2.6% a year over five years, and the
# 40% recovery a senior unsecured CDS is quoted on.
THREE, FIVE, SEVEN = dt.date(2029, 12, 20), dt.date(2031, 12, 20), dt.date(2033, 12, 20)
PILLARS = [(THREE, 0.9550), (FIVE, 0.9060), (SEVEN, 0.8510)]
HAZARD = 0.018
DENSITY = [(MARKET_DATE, 0.015), (FIVE, 0.026)]
RECOVERY = 0.40
CREDIT = "NORTHWIND/SeniorUnSec/XR14/USD"


def years(d: dt.date) -> float:
    """ACT/365F from the close, the clock survival is read on."""
    return (d - MARKET_DATE).days / 365.0


# --- 1. Survival at dated pillars ---------------------------------------------
# A curve solved from CDS quotes, or handed over by a risk system, is a list of
# dated survival probabilities. It returns each one exactly at its pillar.
# Between pillars it reads log-linearly, which is the same as one constant
# hazard per segment: h = -ln(S2 / S1) / (t2 - t1).
pillars = hlx.curves.SurvivalCurve(MARKET_DATE, PILLARS)
between = dt.date(2030, 12, 20)
(t1, s1), (t2, s2) = PILLARS[0], PILLARS[1]
segment_hazard = -log(s2 / s1) / (years(t2) - years(t1))
by_hazard = s1 * exp(-segment_hazard * (years(between) - years(t1)))
print(f"survival {between}  curve {pillars.survival(between):.10f}  by the segment's hazard {by_hazard:.10f}")
print(f"segment hazard 3Y-5Y {segment_hazard:.6%}")
for pillar, survival in PILLARS:
    assert pillars.survival(pillar) == survival, "a pillar returns its probability exactly"
assert pillars.survival(MARKET_DATE) == 1.0
assert abs(pillars.survival(between) - by_hazard) < 1e-14
reads = [pillars.survival(d) for d, _ in PILLARS]
assert reads == sorted(reads, reverse=True), "survival falls with time"

# --- 2. One hazard rate ---------------------------------------------------------
# The simplest credit curve: one intensity for every date, S(t) = exp(-h t).
# The credit triangle is the desk's mental arithmetic: a CDS spread is roughly
# the hazard times the loss given default, s ~ h (1 - R), so 1.8% hazard at 40%
# recovery is about 108bp of running spread.
hazard = hlx.curves.SurvivalCurve.flat_hazard(MARKET_DATE, HAZARD)
print(f"flat hazard 1.8%: survival 5Y {hazard.survival(FIVE):.10f}  exp(-h t) {exp(-HAZARD * years(FIVE)):.10f}")
print(f"credit triangle: spread ~ h (1 - R) = {HAZARD * (1 - RECOVERY) * 1e4:.1f}bp")
assert abs(hazard.survival(FIVE) - exp(-HAZARD * years(FIVE))) < 1e-15

# --- 3. A default density ----------------------------------------------------
# The density f(t) is the probability of default per unit time at t, seen from
# today. Stated linear between nodes, it integrates to the average of its ends
# times the span, and survival is one less that integral. It is how a
# structurer writes a view on when defaults land rather than on spreads.
density = hlx.curves.SurvivalCurve.default_density(MARKET_DATE, DENSITY)
expected = 1.0 - 0.5 * (DENSITY[0][1] + DENSITY[1][1]) * years(FIVE)
print(f"density: survival 5Y {density.survival(FIVE):.10f}  one less the integral {expected:.10f}")
assert abs(density.survival(FIVE) - expected) < 1e-14

# --- 4. Default probabilities over windows -------------------------------------
# The probability of default between two dates is the survival lost over them,
# S(a) - S(b). Over consecutive windows those add up to the probability of
# default by the last date, 1 - S(end). The conditional probability, given
# survival to the start, is 1 - S(b) / S(a): what a counterparty-risk desk
# uses for the chance of default in the next year of a trade still alive.
edges = [MARKET_DATE, THREE, FIVE, SEVEN]
windows = [pillars.survival(a) - pillars.survival(b) for a, b in zip(edges, edges[1:])]
for (a, b), p in zip(zip(edges, edges[1:]), windows):
    conditional = 1.0 - pillars.survival(b) / pillars.survival(a)
    print(f"  default {a} -> {b}: {p:.6f}  given survival to {a}: {conditional:.6f}")
assert all(p > 0.0 for p in windows)
assert abs(sum(windows) - (1.0 - pillars.survival(SEVEN))) < 1e-15

# --- 5. A risky zero coupon -----------------------------------------------------
# A unit the issuer pays at t, with nothing back on default, is worth the
# riskless factor times survival, P(t) S(t). With recovery R paid at t on
# default it is P(t) [S(t) + R (1 - S(t))]. Either way it is worth less than
# the riskless unit, and recovery claws part of the gap back.
market = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_CLOSE)
riskless = market.curve("discount(USD)").discount(FIVE)
no_recovery = riskless * pillars.survival(FIVE)
with_recovery = riskless * (pillars.survival(FIVE) + RECOVERY * (1.0 - pillars.survival(FIVE)))
print(f"5Y unit: riskless {riskless:.10f}  with 40% recovery {with_recovery:.10f}  without {no_recovery:.10f}")
assert no_recovery < with_recovery < riskless

# --- 6. Filed under a credit identity ------------------------------------------
# A market files a survival curve under the full identity (entity, seniority,
# documentation clause, currency) and keeps the recovery beside it, because a
# curve solved from CDS quotes is only meaningful at the recovery those quotes
# assumed. Reading it back returns the same curve and the same recovery.
market = market.with_credit_curve(CREDIT, pillars, recovery=RECOVERY)
for role, key in market.contents():
    print(f"  {role:<11} {key}")
filed, recovery = market.credit_curve(CREDIT)
print(f"filed {CREDIT}: survival 5Y {filed.survival(FIVE):.4f}, recovery {recovery:.0%}")
assert recovery == RECOVERY
assert all(filed.survival(d) == s for d, s in PILLARS)
