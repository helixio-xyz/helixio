"""A payment-in-kind bond at the 2 November 2026 close: coupons paid in more bond.

What it is
    A high-yield or holding-company note whose issuer, short of cash, pays
    each coupon by issuing the holder more of the same bond. Nothing is paid
    in cash until maturity: the face grows at every coupon date, and the whole
    accreted face is redeemed at the end. A leveraged-finance desk prices it
    as a single long-dated cash flow with a lot of credit in it.

Convention
    Each coupon date capitalises the period's interest into the face:
    face_after = face_before x (1 + rate x year fraction), the year fraction on
    the bond's day count. The face is flat between coupon dates, so it
    compounds at the coupon frequency, not continuously. Prices and the
    redemption are quoted per 100 of the original (par) face.

What it shows
    1. the capitalisation schedule, one row per coupon date;
    2. the accreted face compounds, and beats simple interest;
    3. one cash flow, the accreted redemption, valued off the €STR curve;
    4. a rate that is not positive is refused.

Market
    `EUR_CLOSE` (made-up €STR and EURIBOR par closes) from the shared `market`
    module. The bond is made-up data for illustration, not a market record: a
    fictional five-year 9.5% semiannual PIK note, issued May 2025.

Run (from examples/python)
    python -m bonds.pik_bond
    cargo run -p helixio-examples --example bonds-pik_bond
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, MARKET_DATE

# Made-up data for illustration, not a market record: fifteen million of a
# five-year PIK note paying 9.5% a year semiannually on ACT/365 Fixed.
ISSUE = dt.date(2025, 5, 15)
MATURITY = dt.date(2030, 5, 15)
RATE = 0.095
FACE = 15_000_000.0
pik = hlx.products.payment_in_kind_bond(
    "EUR", ISSUE, MATURITY, rate=RATE, frequency=hlx.dates.Frequency.SemiAnnual, day_count=hlx.dates.DayCountFraction.Act365Fixed, face=FACE
)

# --- 1. The capitalisation schedule -----------------------------------------
# One row per coupon date: the face going in, the period's year fraction, the
# interest capitalised (face x rate x year fraction) and the face coming out.
# Each row's face after is the next row's face before: the holder's position
# simply grows, and the interest on it grows with it.
table = hlx.bonds.pik_capitalisations(pik)
print(table)
rows = table.to_dict()
assert len(rows["date"]) == 10, "ten semiannual coupon dates in five years"
assert rows["date"][-1] == MATURITY
for k, (before, tau, amount, after) in enumerate(
    zip(rows["face_before"], rows["year_fraction"], rows["amount"], rows["face_after"])
):
    assert abs(amount - before * RATE * tau) < 1e-6, "the period's interest on the face going in"
    assert abs(after - (before + amount)) < 1e-6
    if k:
        assert before == rows["face_after"][k - 1], "each period starts where the last ended"

# --- 2. The accreted face compounds ------------------------------------------
# The face on any date is the original face grown by every capitalisation on
# or before it, and flat in between. At the close the bond has capitalised
# two coupons (November 2025 and May 2026; November 2026's is two weeks away),
# so the holder already owns more than the original face. By maturity the factor is the
# product of the period factors, which beats simple interest on the original
# face: the coupon earns coupon.
probes = [ISSUE, dt.date(2026, 2, 1), MARKET_DATE, dt.date(2028, 8, 1), MATURITY]
faces = [hlx.bonds.pik_accreted_face(pik, at) for at in probes]
for at, face in zip(probes, faces):
    print(f"face on {at}   {face:,.2f}")
factor = faces[-1] / FACE
years = sum(rows["year_fraction"])
print(f"factor at maturity       {factor:.10f}")
print(f"simple interest 1 + r t  {1.0 + RATE * years:.10f}")
assert faces[0] == FACE
assert all(a <= b for a, b in zip(faces, faces[1:])), "the face never shrinks"
assert faces[2] == rows["face_after"][1], "at the close: two capitalisations behind it"
assert faces[-1] == rows["face_after"][-1]
assert factor > 1.0 + RATE * years, "compounding beats simple interest"

# --- 3. One cash flow, off the curve -----------------------------------------
# A PIK pays nothing until maturity, when it redeems the accreted face, quoted
# per 100 of par. Its value today is that one flow at the €STR discount
# factor. A real desk would add the issuer's credit spread on top; on the
# risk-free curve this is the value with no default.
market = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("EUR", EUR_CLOSE)
redemption = hlx.bonds.pik_accreted_redemption(pik)
value = pik.npv(market)
df = market.curve("discount(EUR)").discount(MATURITY)
print(f"redemption per 100   {redemption:.6f}")
print(f"value off the curve  {value:,.2f}")
assert abs(redemption - 100.0 * factor) < 1e-9
assert abs(value - redemption / 100.0 * FACE * df) < 1e-6, "one flow at its discount factor"
assert value > faces[2], "a 9.5% coupon over a ~2.5% curve: worth more than its face today"

# --- 4. A rate that is not positive is refused ---------------------------------
# A zero rate capitalises nothing (it is a zero-coupon bond under another
# name) and a negative one would shrink the face, which no PIK indenture
# writes. Both are refused at booking.
refusals = 0
for rate in (0.0, -0.01):
    try:
        hlx.products.payment_in_kind_bond(
            "EUR", ISSUE, MATURITY, rate=rate, frequency=hlx.dates.Frequency.SemiAnnual, day_count=hlx.dates.DayCountFraction.Act365Fixed, face=FACE
        )
    except ValueError as refused:
        refusals += 1
        print(f"rate {rate:.2%} refused: {refused}")
assert refusals == 2
