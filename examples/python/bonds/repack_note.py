"""A single-asset repack note at the 2 November 2026 close: an SPV, a bond, a swap, and the gap.

What it is
    A special-purpose vehicle (SPV) buys a corporate bond and enters an asset
    swap with an arranging bank: the SPV pays the bond's fixed coupons to the
    bank and receives three-month EURIBOR plus a spread, which it passes to the
    notes it issues. Investors get a floating note on the bond issuer's credit;
    the bank holds a swap secured only on that bond. If the issuer defaults,
    the swap terminates, the bond is sold for its recovery, and the bank is
    paid its swap close-out from that recovery first (bank senior). Whatever
    the recovery does not cover is the bank's loss: the repack "gap".

Convention
    The swap is par-par: the SPV buys the bond at par and the swap's floating
    leg runs on the face. Recourse is limited to the collateral, so the bank
    and the noteholders together own exactly the bond, nothing more. The gap
    is charged on the floating reset dates: on each, the issuer's default
    probability over the period times the gap expected if it defaults then,
    discounted. The swap exposure behind the gap is read under a one-factor
    Hull-White model of EUR rates.

What it shows
    1. the structure: the collateral, the swap, the bank's and the notes' sides;
    2. the collateral is conserved: the bank plus every note is the bond;
    3. the gap charge, row by row;
    4. recovery closes the gap;
    5. what the closed form refuses: a valuation trigger needs the simulation.

Limitations (the repack note is partial)
    The closed-form engines refuse a valuation trigger; only the Monte Carlo
    simulation (`hlx.credit.simulate_repack_gap`) prices one. A cross-currency
    note is priced by the simulation alone, its issuer's survival read as is
    (no quanto default adjustment) and its FX rate lognormal. Stochastic
    recovery is the simulation's alone, independent of the state, with no
    risk row. Under correlation the issuer's CDS reprices within 1bp, not
    exactly. This example stays on the independent closed form.

Market
    `EUR_CLOSE` (made-up €STR and EURIBOR par closes) from the shared `market`
    module. The issuer's credit (a flat 2.4% hazard), the recoveries, the
    Hull-White parameters and the bond and swap terms are made-up data for
    illustration, not a market record; the issuer, Exampleco, is fictional.

Run (from examples/python)
    python -m bonds.repack_note
    cargo run -p helixio-examples --example bonds-repack_note
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, MARKET_DATE

# Made-up data for illustration, not a market record: Exampleco's senior
# unsecured 3.60% annual bond, 30/360, from 4 November 2026 to 4 November 2031,
# two million face, swapped into EURIBOR 3M + 65bp. Its credit is a flat 2.4%
# hazard; Hull-White mean reversion 3%, normal vol 1%.
ISSUER = "EXAMPLECO/SeniorUnSec/MM14/EUR"
FACE = 2_000_000.0
START, MATURITY = dt.date(2026, 11, 4), dt.date(2031, 11, 4)
COUPON = 0.036
SPREAD = 0.0065
HAZARD = 0.024
EURIBOR = "EUR-EURIBOR-3M"


def bond(issuer=None):
    """The collateral: tagged to its issuer's credit, or the plain bond."""
    plain = hlx.products.fixed_rate_bond(
        "EUR", START, MATURITY, coupon=COUPON, frequency=hlx.dates.Frequency.Annual, day_count=hlx.dates.DayCountFraction.Thirty360, face=FACE
    )
    return hlx.products.callable_bond(plain, [], issuer=issuer)


def market_recovering(recovery):
    """The EUR close, the issuer's credit at `recovery`, and the rate model."""
    return (
        hlx.MarketContext(MARKET_DATE)
        .with_recipe_quotes("EUR", EUR_CLOSE)
        .with_credit_curve(ISSUER, hlx.curves.SurvivalCurve.flat_hazard(MARKET_DATE, HAZARD), recovery)
        .with_hull_white("EUR", 0.03, 0.01)
    )


# --- 1. The structure -----------------------------------------------------------
# What no recipe builds joins the market by hand: the issuer's survival curve
# with its recovery, and the Hull-White parameters the swap's future exposure
# is read under. The swap is struck on the plain bond at par; the note is booked
# twice, once from the bank's side (its swap facing the SPV, less the gap it
# bears) and once per unit of note notional (what an investor holds).
market = market_recovering(0.05)
swap = hlx.products.asset_swap(bond(), START, EURIBOR, hlx.dates.Frequency.Quarterly, notional=FACE, dirty_price=100.0, spread=SPREAD)
bank = hlx.products.repack_note(swap, ISSUER, notional=FACE)
notes = hlx.products.repack_note(swap, ISSUER, notional=FACE, repack_role=hlx.products.RepackRole.Noteholder)
print(f"bank side       {bank.npv(market):,.2f}")
print(f"one unit note   {notes.npv(market):.6f}")

# --- 2. The collateral is conserved ------------------------------------------
# Recourse is limited to the bond, so whatever the swap is worth to the bank is
# taken from the noteholders and nothing comes from outside: the bank's side
# plus every note (the notional's worth of units) is exactly the
# credit-risky bond's value.
book = hlx.Book().add("BANK-SWAP", bank, 1.0).add("NOTES", notes, FACE)
book.attach_market(market)
held = book.npv(as_of=MARKET_DATE)
collateral = bond(issuer=ISSUER).npv(market)
print(f"bank + notes    {held:,.2f}")
print(f"collateral      {collateral:,.2f}")
assert abs(held - collateral) < 1e-10 * collateral, "the structure holds the bond and nothing else"

# --- 3. The gap charge, row by row ---------------------------------------------
# On each floating reset date the charge adds the probability the issuer
# defaults in the period ending there, times the gap the bank expects if it
# does (the swap's positive close-out less the recovery left for it,
# undiscounted at the date), discounted to today on €STR. The charge is the
# sum of the rows, and every row is that product.
gap = hlx.credit.repack_gap(bank, market)
charge = gap.charge()
rows = gap.records().to_dict()
estr = market.curve("discount(EUR)")
print(f"default dates   {len(rows['date'])}")
print(f"gap charge      {charge:,.2f}")
for day, p, expected, part in list(zip(rows["date"], rows["default_probability"], rows["expected_gap"], rows["contribution"]))[:4]:
    print(f"  {day}  p {p:.6f}  gap {expected:12,.2f}  part {part:10,.4f}")
assert abs(sum(rows["contribution"]) - charge) < 1e-12 * max(1.0, abs(charge)), "the charge is its rows"
for day, p, expected, part in zip(rows["date"], rows["default_probability"], rows["expected_gap"], rows["contribution"]):
    assert abs(part - p * expected * estr.discount(day)) < 1e-9, "probability x gap x discount"
assert charge > 0.0

# --- 4. Recovery closes the gap ----------------------------------------------
# The bank is paid from the bond's recovery first. The more the bond recovers,
# the less of the swap's close-out is left unpaid; at a high enough recovery
# the gap is gone entirely.
recoveries = (0.02, 0.05, 0.10, 0.40)
charges = [hlx.credit.repack_gap(bank, market_recovering(r)).charge() for r in recoveries]
for r, c in zip(recoveries, charges):
    print(f"recovery {r:.2f}   charge {c:12,.4f}")
assert all(a > b for a, b in zip(charges, charges[1:])), "more recovery, less gap"
assert 0.0 <= charges[-1] < 1e-6, "recovery covers the swap: no gap"

# --- 5. What the closed form refuses -----------------------------------------
# Many repacks carry a valuation trigger: if the collateral's market value
# falls below a level on a monitoring date, the deal unwinds and the bond is
# sold some days later. The path-dependence of that sale is beyond the closed
# forms, which refuse it rather than ignore it; the Monte Carlo simulation
# prices it (not run here).
trigger = hlx.products.ValuationTrigger(0.80, [dt.date(2027, 11, 4), dt.date(2028, 11, 6)], 10)
triggered = hlx.products.repack_note(swap, ISSUER, notional=FACE, trigger=trigger)
try:
    hlx.credit.repack_gap(triggered, market)
except hlx.PricingError as refused:
    print("closed form with a trigger:", refused)
else:
    raise AssertionError("the closed forms must refuse a valuation trigger")
