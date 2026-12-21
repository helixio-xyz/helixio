"""A credit-linked note: a bond that carries a name's default risk, in seven steps.

What it is
    A credit-linked note (CLN) is a funded way to sell protection. The investor
    pays the face up front and receives a coupon above the riskless rate; if
    the reference entity survives to maturity the face is repaid, and if it
    defaults the note ends early and pays back only the recovery on the face.
    Banks issue CLNs to lay off a name's credit risk to investors who cannot
    or will not trade CDS; the investor is long the credit, exactly as a CDS
    seller is, but has paid cash for it.

Convention
    Booked on the standard CDS calendar: coupons quarterly on the IMM dates
    (20 March, June, September, December), Act/360, maturing on the 20 June or
    20 December roll, the reference credit keyed by its full identity. The
    note's value has three parts: the coupons, each paid only if the name
    survives to its date; the redemption of the face if it survives to
    maturity; and the recovery on the face paid at a default before then. A
    note may fix its recovery in its terms instead of reading the market's.

What it shows
    1. the rates curve;
    2. the reference name, and the CDS spread it trades at;
    3. the note's three components, which add up to its value;
    4. the issuer holds the investor's value with the sign turned;
    5. the price of credit: the same note with no default risk is worth more;
    6. a fixed recovery changes only the recovery component;
    7. the investor's risk: long the credit, short rates, long recovery.

Market
    `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared `market` module.
    The name's hazard and recovery and the note's terms are made-up data for
    illustration, not a market record; the reference entity is fictional.

Run (from examples/python)
    python -m credit.credit_linked_note
    cargo run -p helixio-examples --example credit-credit_linked_note
"""

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

# Made-up data for illustration, not a market record. A fictional utility,
# Halcyon Power, on a flat 1.8% hazard with 40% recovery (about 107bp of CDS
# spread), and a five-year note on it paying 5.20% on 5 million of face.
NAME, HALCYON = "HALCYON", "HALCYON/SeniorUnSec/XR14/USD"
HAZARD, RECOVERY = 0.018, 0.40
FACE, COUPON = 5_000_000.0, 0.0520
FIXED_RECOVERY = 0.25


def name_on(hazard):
    """The rates market with Halcyon on a flat `hazard`."""
    return rates.with_credit_curve(
        HALCYON, hlx.curves.SurvivalCurve.flat_hazard(MARKET_DATE, hazard), recovery=RECOVERY
    )


# --- 1. Mark the rates curve ---------------------------------------------------
# The note's cash discounts on USD SOFR OIS: the riskless curve the coupon's
# credit spread is measured against.
rates = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
)
print("rates:", rates.contents()[:2])

# --- 2. The reference name -------------------------------------------------------
# The note's credit is the name's CDS credit: the same survival curve, keyed by
# the same identity. Its five-year CDS par spread is what a desk would charge
# to sell the same protection unfunded.
market = name_on(HAZARD)
cds = hlx.products.credit_default_swap(MARKET_DATE, NAME, "USD", "5Y", notional=FACE, coupon=0.0100)
spread = cds.par_spread(market)
print(f"{HALCYON}: 5Y CDS par spread {spread * 1e4:.2f}bp")
assert abs(spread - HAZARD * (1.0 - RECOVERY)) < 0.0005

# --- 3. The note's three components ---------------------------------------------
# The investor's value is the coupons weighted by survival to each payment,
# plus the face weighted by survival to maturity, plus the recovery on the face
# weighted by the chance of default in each period. The three add up to the
# note's value; with a coupon well above the riskless rate and the credit
# spread together, it is worth more than its face.
note = hlx.products.credit_linked_note(MARKET_DATE, NAME, "USD", "5Y", notional=FACE, coupon=COUPON)
parts = hlx.credit.note_components(note, market)
coupons, redemption, recovery = parts.coupons, parts.redemption, parts.recovery
value = note.npv(market)
print(f"coupons {coupons:,.2f}  redemption {redemption:,.2f}  recovery {recovery:,.2f}  value {value:,.2f}")
assert abs(value - (coupons + redemption + recovery)) < 1e-6
assert redemption < FACE and recovery < RECOVERY * FACE, "both are weighted by probabilities"

# --- 4. Issuer and investor -------------------------------------------------------
# The issuing bank owes the coupons, the redemption and the recovery: the same
# note from the other side.
issued = hlx.products.credit_linked_note(MARKET_DATE, NAME, "USD", "5Y", notional=FACE, coupon=COUPON, position=hlx.products.Position.Short)
print(f"issuer {issued.npv(market):,.2f}")
assert issued.npv(market) == -value

# --- 5. The price of credit -------------------------------------------------------
# On a name that cannot default, every coupon and the face are paid for
# certain and nothing is left to recover: the note is a riskless bond, worth
# more. The gap is what the credit risk costs the investor, and what the
# coupon's spread is paid for.
riskless = name_on(0.0)
parts = hlx.credit.note_components(note, riskless)
r_coupons, r_redemption, r_recovery = parts.coupons, parts.redemption, parts.recovery
print(f"riskless value {note.npv(riskless):,.2f}; credit costs {note.npv(riskless) - value:,.2f}")
assert note.npv(riskless) > value
assert r_recovery == 0.0 and r_coupons > coupons and r_redemption > redemption

# --- 6. A fixed recovery ------------------------------------------------------------
# Some notes fix the recovery in their terms (a "digital" or fixed-recovery
# CLN) rather than settling at the auction. Fixed at 25% against the market's
# 40%, the investor recovers less on a default; the coupons and the redemption,
# which are paid only on survival, are unchanged.
fixed = hlx.products.credit_linked_note(
    MARKET_DATE, NAME, "USD", "5Y", notional=FACE, coupon=COUPON, fixed_recovery=FIXED_RECOVERY
)
parts = hlx.credit.note_components(fixed, market)
f_coupons, f_redemption, f_recovery = parts.coupons, parts.redemption, parts.recovery
print(f"fixed 25% recovery: recovery {f_recovery:,.2f}, value {fixed.npv(market):,.2f}")
assert (f_coupons, f_redemption) == (coupons, redemption)
assert abs(f_recovery - recovery * FIXED_RECOVERY / RECOVERY) < 1e-6, "recovery scales with the rate"

# --- 7. The investor's risk ---------------------------------------------------------
# The investor is long the credit: one basis point more hazard loses money
# (negative CS01), as for a protection seller. It holds a fixed-coupon bond,
# so higher rates lose money too (negative DV01). A higher recovery pays more
# on default (positive RECOVERY01). The CS01 agrees with a bump of the curve.
book = hlx.Book().add("HAL-CLN", note, 1.0)
book.attach_market(market)
report = book.report([hlx.risk.credit.CS01, hlx.risk.rates.DV01, hlx.risk.credit.RECOVERY01])
print(report)
measures = {m: report.where(measure=m).one("value") for m in ("CS01", "DV01", "RECOVERY01")}
pnl = book.under(hlx.Scenario("+1bp").shift(f"credit({HALCYON})", 0.0001)).npv() - book.npv()
print(f"CS01 {measures['CS01']:,.2f} against the bump {pnl:,.2f}")
assert measures["CS01"] < 0.0 and measures["DV01"] < 0.0 and measures["RECOVERY01"] > 0.0
assert abs(pnl - measures["CS01"]) < 0.01 * abs(measures["CS01"])
