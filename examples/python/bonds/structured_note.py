"""A bank's EURIBOR-linked note at the 2 November 2026 close: coupons, face, issuer.

What it is
    A structured note is a bond whose coupons are any leg the issuer cares to
    write: here three years of three-month EURIBOR plus a margin, paid
    quarterly, with the face redeemed on the last coupon date. An investor
    buys it from the issuing bank's medium-term-note programme; the bank hedges
    the coupons with swaps and keeps the funding. The investor carries the
    bank's credit, so the note is priced off the risk-free curves and then
    marked down for the issuer: by a spread on its discounting, or by the
    issuer's survival probabilities.

Convention
    EURIBOR 3M fixes two TARGET business days before each quarterly period
    starts, accrues ACT/360, and pays on the period end rolled modified
    following. The note's coupons project on the EURIBOR 3M curve and discount
    on €STR; it is quoted dirty per 100 of face. An issuer spread lowers the
    discounting only, never the projected coupons. A credit-tagged note is
    weighted by the issuer's survival and recovers a fraction of the face on
    default.

What it shows
    1. the coupon leg: EURIBOR 3M plus a margin, received quarterly;
    2. the note is its coupons plus its discounted face;
    3. the issuer spread implied by a quote, pinned, gives the quote back;
    4. tagged to the issuer's credit: no hazard is the plain note, more is less.

Market
    `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) from the shared
    `market` module. The note, its quote and the issuer's hazard rates are
    made-up data for illustration, not a market record: a fictional bank.

Run (from examples/python)
    python -m bonds.structured_note
    cargo run -p helixio-examples --example bonds-structured_note
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, MARKET_DATE

# Made-up data for illustration, not a market record: a three-year note of a
# fictional bank, "Corvina Bank", paying EURIBOR 3M + 60bp quarterly on eight
# million of face from 6 November 2026, quoted 98.40 dirty; the bank's senior
# unsecured credit at flat hazard rates of 1% and 3% a year, 40% recovery.
START = dt.date(2026, 11, 6)
END = dt.date(2029, 11, 6)
FACE = 8_000_000.0
MARGIN = 0.0060
QUOTE = 98.40
ISSUER = "CORVINA/SeniorUnSec/MM14/EUR"
KEY = "CORVINA-NOTE-2029"
RECOVERY = 0.40

market = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("EUR", EUR_CLOSE)

# --- 1. The coupon leg ----------------------------------------------------------
# The coupons are an ordinary floating leg: a quarterly schedule on the TARGET
# calendar, each period paying EURIBOR 3M fixed two business days before it
# starts, plus the margin, on ACT/360. The first period starts after today, so
# every coupon is still projected off the EURIBOR curve and no fixing is
# needed. The note receives this leg: from the investor's side.
target = hlx.Calendar("EUTA")
quarterly = hlx.dates.schedule(START, END, hlx.dates.Frequency.Quarterly, target)
paying = quarterly.payment_dates(0, target)
leg = hlx.legs.ibor_leg(
    quarterly, paying, "EUR", notional=FACE, index="EUR-EURIBOR-3M", day_count=hlx.dates.DayCountFraction.Act360, spread=MARGIN,
    direction=hlx.legs.Direction.Receive, discount="EUR",
)
coupons = leg.npv(market)
print(f"coupons             {len(paying)}, last paid {paying[-1]}")
print(f"coupons, today      {coupons:,.2f}")
assert len(paying) == 12, "three years of quarters"
assert coupons > 0.0, "a received leg of positive rates"

# --- 2. The note is its coupons plus its discounted face -------------------------
# Wrapping the leg as a note adds one flow: the face, redeemed on the last
# payment date, discounted on €STR like everything else. Nothing else is
# added, so the note's value splits exactly into the two. Desks quote it per
# 100 of face.
note = hlx.products.structured_note(leg, face=FACE)
value = note.npv(market)
face_today = FACE * market.curve("discount(EUR)").discount(paying[-1])
dirty = hlx.bonds.note_dirty_price(note, market)
print(f"face, discounted    {face_today:,.2f}")
print(f"note                {value:,.2f}")
print(f"per 100             {dirty:.6f}")
assert abs(value - (coupons + face_today)) < 1e-6
assert abs(dirty - value / FACE * 100.0) < 1e-12
# EURIBOR plus a margin projects above the €STR discounting, so a risk-free
# floater with a positive margin is worth more than par.
assert dirty > 100.0

# --- 3. The issuer spread implied by a quote -----------------------------------
# The note trades at 98.40, below its risk-free value: the market charges for
# the bank's credit and the note's illiquidity. The z-spread is the flat
# spread on the note's discounting that reprices that quote; the coupons still
# project spread-free, since EURIBOR does not care who pays it. Pinned under
# the note's own key, the spread gives the quote back, and a wider one gives a
# lower price.
z = hlx.bonds.note_z_spread(note, market, QUOTE)
pinned = market.with_security_spread(KEY, hlx.curves.SpreadCurve.flat(MARKET_DATE, z))
marked = hlx.products.structured_note(leg, face=FACE, security_spread=KEY)
repriced = hlx.bonds.note_dirty_price(marked, pinned)
wider = hlx.bonds.note_dirty_price(
    marked, market.with_security_spread(KEY, hlx.curves.SpreadCurve.flat(MARKET_DATE, z + 0.0001))
)
print(f"quoted per 100      {QUOTE:.2f}")
print(f"z-spread            {z * 10_000:.4f} bp")
print(f"repriced per 100    {repriced:.6f}")
print(f"at +1bp per 100     {wider:.6f}")
assert z > 0.0, "a quote below the risk-free value implies a positive spread"
assert abs(repriced - QUOTE) < 1e-8
assert wider < repriced, "price falls as the spread rises"

# --- 4. Tagged to the issuer's credit ---------------------------------------------
# Instead of a spread, the note can carry the bank's credit curve: each
# coupon is weighted by the probability the bank survives to pay it, and a
# default inside a period recovers 40% of the face at the period's midpoint.
# With zero hazard nothing can default, so the tagged note is the plain note;
# each step up in the hazard rate takes value away.
def credit_market(hazard):
    return market.with_credit_curve(ISSUER, hlx.curves.SurvivalCurve.flat_hazard(MARKET_DATE, hazard), RECOVERY)


tagged = hlx.products.structured_note(leg, face=FACE, issuer=ISSUER)
riskless, low, high = (tagged.npv(credit_market(h)) for h in (0.0, 0.01, 0.03))
print(f"no default risk     {riskless:,.2f}")
print(f"hazard 1%           {low:,.2f}")
print(f"hazard 3%           {high:,.2f}")
assert abs(riskless - value) < 1e-6, "no hazard is the plain note"
assert riskless > low > high, "more hazard, less value"
# Recovery puts a floor under the loss: even at 3% a year the note keeps more
# than the recovered fraction of its risk-free value.
assert high > RECOVERY * riskless
