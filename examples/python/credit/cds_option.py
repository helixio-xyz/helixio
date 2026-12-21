"""An option on a credit default swap, payer and receiver, in seven steps.

What it is
    A CDS option (a credit swaption) is the right, on an expiry date, to enter
    a CDS at a strike spread. A payer is the right to buy protection at the
    strike (it pays off when the name widens); a receiver, the right to sell it
    (it pays off when the name tightens). Credit desks use payers to hedge a
    blow-out cheaply and sell receivers to earn premium on a view that spreads
    will not tighten far.

Convention
    Quoted and priced with Black's formula on the forward spread: the
    underlying is the standard CDS that starts on expiry, its forward par
    spread the forward, its forward risky annuity (the premium leg's value per
    unit of spread, survival-weighted) the numeraire. A single-name option
    knocks out if the name defaults before expiry; a "front-end protection"
    style instead settles that early default as the payer's protection. The
    vol is the market's credit vol for the name by expiry; the underlying
    pays the standard 100bp coupon quarterly, Act/360.

What it shows
    1. the rates curve;
    2. the name's survival curve and its credit vol by expiry;
    3. the underlying and its forward spread;
    4. payer and receiver, tied by put-call parity;
    5. long and short, and the strike: a payer falls as the strike rises;
    6. knockout against front-end protection, worth the early default leg;
    7. vega: the ladder adds to the total, and agrees with a bump.

Limitations
    Partial in this release: the credit vol is by expiry per name, with no
    strike dimension (no smile); an index option is the Index style, its
    exercise price on the index's standard annuity, and is not shown here.

Market
    `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared `market` module.
    The name's hazard, recovery and credit vols are made-up data for
    illustration, not a market record; the reference entity is fictional.

Run (from examples/python)
    python -m credit.cds_option
    cargo run -p helixio-examples --example credit-cds_option
"""

import datetime as dt
import math

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

# Made-up data for illustration, not a market record. A fictional airline,
# Kestrel Air, on a flat 2.2% hazard with 40% recovery (about 130bp of par
# spread), and its credit vol by expiry in years: a downward-sloping term
# structure, as short-dated credit vol usually trades above long.
NAME, KESTREL = "KESTREL", "KESTREL/SeniorUnSec/XR14/USD"
HAZARD, RECOVERY = 0.022, 0.40
CREDIT_VOLS = [(0.25, 0.52), (0.5, 0.48), (1.0, 0.44)]
EXPIRY = dt.date(2027, 3, 22)
STRIKE = 0.0150
NOTIONAL = 20_000_000.0

# --- 1. Mark the rates curve ---------------------------------------------------
# Option premium and underlying both discount on USD SOFR OIS.
rates = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
)
print("rates:", rates.contents()[:2])

# --- 2. The name and its credit vol ---------------------------------------------
# The survival curve prices the underlying; the credit vol surface is the
# Black vol of the forward spread by option expiry, pinned under the same
# credit identity as the curve, so a desk holding several names keeps one
# surface per name.
vols = hlx.vols.CreditVolSurface(CREDIT_VOLS)
market = rates.with_credit_curve(
    KESTREL, hlx.curves.SurvivalCurve.flat_hazard(MARKET_DATE, HAZARD), recovery=RECOVERY
).with_credit_vols(KESTREL, vols)
t = (EXPIRY - MARKET_DATE).days / 365.0
print(f"credit vol at {t:.3f}y: {vols.vol(t):.4f}")
assert vols.vol(0.5) < vols.vol(t) < vols.vol(0.25), "interpolated between its expiries"

# --- 3. The underlying and its forward spread -----------------------------------
# The option exercises into the standard five-year CDS traded on the expiry
# date, 22 March 2027: protection from the next day to 20 June 2032, five
# years on from the March roll. Today that contract is a forward-starting CDS;
# its par spread on today's curves is the forward spread the option is struck
# against.
underlying = hlx.products.credit_default_swap(EXPIRY, NAME, "USD", "5Y", notional=NOTIONAL, coupon=0.0100)
forward_par = underlying.par_spread(market)
print(f"underlying {dict(underlying.contract_dates())}, forward spread {forward_par * 1e4:.2f}bp")

# --- 4. Payer and receiver, and put-call parity ---------------------------------
# Struck at 150bp, out of the money for the payer (the forward is about 131bp)
# and in the money for the receiver. Black on the forward spread returns the
# value with the forward and the risky annuity it used; a payer less a receiver
# is a forward CDS struck at the strike, worth annuity x (forward - strike).
payer = hlx.products.credit_default_swap_option(underlying, EXPIRY, strike=STRIKE, side=hlx.products.Side.Payer)
receiver = hlx.products.credit_default_swap_option(underlying, EXPIRY, strike=STRIKE, side=hlx.products.Side.Receiver)
p, r = payer.npv(market), receiver.npv(market)
option = hlx.credit.cds_option_value(
    underlying, EXPIRY, strike=STRIKE, vol=vols.vol(t), side=hlx.products.Side.Payer, market=market
)
black, forward, annuity = option.npv, option.forward, option.annuity
implied = hlx.credit.cds_option_implied_vol(
    underlying, EXPIRY, strike=STRIKE, premium=black, side=hlx.products.Side.Payer, market=market
)
assert abs(implied - vols.vol(t)) < 1e-8
spot = hlx.products.credit_default_swap(MARKET_DATE, NAME, "USD", "5Y", notional=NOTIONAL, coupon=0.0100)
jump = hlx.credit.cds_jump_to_default(spot, market)
print(f"implied volatility {implied:.6f}, spot CDS jump {jump:,.2f}")
print(f"payer {p:,.2f}  receiver {r:,.2f}  forward {forward * 1e4:.2f}bp  annuity {annuity:,.0f}")
assert p > 0.0 and r > 0.0
assert abs(black - p) < 1e-6, "the product and the formula agree"
assert abs(forward - forward_par) < 1e-12, "the forward is the underlying's par spread"
assert abs((p - r) - annuity * (forward - STRIKE)) < 1e-6, "put-call parity"

# --- 5. Long and short, and the strike --------------------------------------------
# The seller of the option holds the buyer's value with the sign turned. A
# higher strike makes protection dearer to exercise into: the payer is worth
# less and the receiver more.
short = hlx.products.credit_default_swap_option(underlying, EXPIRY, strike=STRIKE, side=hlx.products.Side.Payer, position=hlx.products.Position.Short)
assert short.npv(market) == -p
strikes = [0.0110, 0.0130, 0.0150, 0.0170]
payers = [
    hlx.products.credit_default_swap_option(underlying, EXPIRY, strike=k, side=hlx.products.Side.Payer).npv(market) for k in strikes
]
receivers = [
    hlx.products.credit_default_swap_option(underlying, EXPIRY, strike=k, side=hlx.products.Side.Receiver).npv(market)
    for k in strikes
]
for k, pay, rec in zip(strikes, payers, receivers):
    print(f"  strike {k * 1e4:5.0f}bp  payer {pay:12,.2f}  receiver {rec:12,.2f}")
assert all(a > b for a, b in zip(payers, payers[1:])), "a payer falls as the strike rises"
assert all(a < b for a, b in zip(receivers, receivers[1:])), "a receiver rises with it"

# --- 6. Knockout against front-end protection ---------------------------------------
# A single-name option dies if the name defaults before expiry. Booked with
# front-end protection, the payer is settled that default instead, as if it
# had bought protection today: the difference is the loss given default times
# the chance of defaulting by expiry, notional x (1 - R) x (1 - Q(T)), paid at
# expiry and discounted. A receiver would never exercise into a defaulted
# name, so its value does not change.
fep_payer = hlx.products.credit_default_swap_option(
    underlying, EXPIRY, strike=STRIKE, side=hlx.products.Side.Payer, style=hlx.products.CdsOptionStyle.FrontEndProtection
)
fep_receiver = hlx.products.credit_default_swap_option(
    underlying, EXPIRY, strike=STRIKE, side=hlx.products.Side.Receiver, style=hlx.products.CdsOptionStyle.FrontEndProtection
)
default_by_expiry = 1.0 - math.exp(-HAZARD * t)  # a flat hazard on Act/365F
early_default = NOTIONAL * (1.0 - RECOVERY) * default_by_expiry * market.discount_factor("USD", EXPIRY)
print(f"front-end protection {fep_payer.npv(market) - p:,.2f}, by hand {early_default:,.2f}")
assert abs((fep_payer.npv(market) - p) - early_default) < 1e-6
assert fep_receiver.npv(market) == r

# --- 7. Vega ----------------------------------------------------------------------
# Credit vega is the value change per vol point. The ladder spreads it over the
# surface's expiries, the two either side of the option's (0.25y and 0.5y),
# and adds up to the total; moving every node of the surface up one point
# agrees with it to first order.
book = hlx.Book().add("KES-PAYER", payer, 1.0)
book.attach_market(market)
report = book.report([hlx.risk.credit.CREDIT_VEGA, hlx.risk.credit.CREDIT_VEGA_LADDER])
print(report)
vega = report.where(measure="CREDIT_VEGA").one("value")
ladder = report.where(measure="CREDIT_VEGA_LADDER")["value"]
up = rates.with_credit_curve(
    KESTREL, hlx.curves.SurvivalCurve.flat_hazard(MARKET_DATE, HAZARD), recovery=RECOVERY
).with_credit_vols(KESTREL, hlx.vols.CreditVolSurface([(x, v + 0.01) for x, v in CREDIT_VOLS]))
bumped = payer.npv(up) - p
print(f"vega {vega:,.2f}, ladder sum {sum(ladder):,.2f}, one vol point by hand {bumped:,.2f}")
assert vega > 0.0, "an option is worth more the more the spread can move"
assert abs(sum(ladder) - vega) < 1e-6
assert abs(bumped - vega) < 0.01 * vega
