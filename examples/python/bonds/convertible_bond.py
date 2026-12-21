"""A convertible bond at the 2 November 2026 close: a bond and a call on the share.

What it is
    A convertible bond pays fixed coupons like any bond, and at maturity lets
    the holder take a fixed number of shares instead of the principal. The
    holder converts when the shares are worth more than the face, so the note
    is a bond with a call option on the share attached. Companies issue it to
    borrow at a lower coupon; investors buy it for equity upside with a bond's
    floor.

Convention
    USD-CONVERTIBLE: semiannual coupons on 30/360, valued per 100 of face. The
    conversion ratio is the number of shares per 100 of face, so the
    conversion price, the share price at which converting breaks even, is 100
    divided by the ratio. Conversion is at maturity only and the coupons are
    kept either way. The value is the bond's flows discounted on the SOFR
    curve plus a European call, struck at the conversion price, on ratio x
    face / 100 shares, priced by Black-Scholes on the share's forward.

What it shows
    1. one statement from the USD close, the share's spot and its vol grid to
       a market;
    2. a five-year convertible, its dates and its conversion price;
    3. bond floor plus conversion option: the two parts add up to the note,
       which is worth more than the floor and more than converting today;
    4. the conversion ratio: more shares per 100 of face are worth more;
    5. the share price: the note rises with the share, sits on the bond floor
       when the share is far below the conversion price and follows the shares
       when it is far above.

    6. Early conversion, an issuer call, a holder put and a 120 bp credit spread.
    7. Check price and CS01 across grids with a term structure of spreads.

Limitations
    Steps 1–5 use maturity conversion and risk-free discounting. Step 6
    uses a constant maturity yield and a credit spread weighted by cash
    redemption probability. The underlying pays no dividends.

Market
    `USD_SOFR_CLOSE` (made-up par closes) from the shared `market` module. The
    share NWND (Northwind, a fictional company), its spot and its vol grid
    below are made-up data for illustration, not a market record; so are the
    note's terms.

Run (from examples/python)
    python -m bonds.convertible_bond
    cargo run -p helixio-examples --example bonds-convertible_bond
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: NWND's spot, and its
# lognormal vol grid at three expiries by strike.
SPOT = 84.50
EXPIRIES = [dt.date(2027, 11, 19), dt.date(2029, 11, 16), dt.date(2031, 11, 21)]
STRIKES = [80.0, 100.0, 120.0]
VOLS = [
    [0.300, 0.270, 0.250],
    [0.290, 0.265, 0.250],
    [0.280, 0.260, 0.250],
]
# Made-up terms: a five-year 2.00% note issued on 15 May 2026, each 100 of
# face convertible into one share, so the conversion price is 100.
ISSUE, MATURITY = dt.date(2026, 5, 15), dt.date(2031, 5, 15)
COUPON, RATIO = 0.02, 1.0


def marked(spot):
    """The USD close with NWND's spot and vol grid pinned beside it."""
    surface = hlx.vols.FutureOptionVolSurface(MARKET_DATE, EXPIRIES, STRIKES, VOLS, hlx.vols.VolConvention.Lognormal)
    return (
        hlx.MarketContext(MARKET_DATE)
        .with_recipe_quotes("USD", USD_SOFR_CLOSE)
        .with_equity_spot("NWND", spot)
        .with_equity_vols("NWND", surface)
    )


def convertible(ratio=RATIO):
    """The 2.00% note convertible into `ratio` NWND shares per 100 of face."""
    return hlx.templates.get("USD-CONVERTIBLE").convertible_bond(
        ISSUE, MATURITY, coupon=COUPON, equity="NWND", conversion_ratio=ratio
    )


# --- 1. Mark the market --------------------------------------------------------
# A convertible reads three things: the dollar curve for its coupons and
# principal, and the share's spot and vol surface for the right to convert.
# Spot and vols are pinned under the share's name.
market = marked(SPOT)
print(f"NWND spot {market.equity_spot('NWND')}; holds {market.contents()}")
assert market.equity_spot("NWND") == SPOT

# --- 2. Book the convertible ---------------------------------------------------
# The template supplies the semiannual 30/360 coupon schedule; the trade names
# the share and the ratio. At one share per 100 of face the holder converts
# only if NWND ends above 100, some 18% above today's 84.50.
note = convertible()
dates = dict(note.contract_dates())
value = note.npv(market)
print(f"issue {dates['issue']}  maturity {dates['maturity']}  conversion price {100.0 / RATIO:.2f}")
print(f"convertible at ratio {RATIO:.2f}: {value:.6f}")
assert (dates["issue"], dates["maturity"]) == (ISSUE, MATURITY)

# --- 3. Bond floor plus conversion option --------------------------------------
# Never converting leaves the plain bond: the bond floor. The right to swap
# 100 of face for one share at maturity is a call on the share struck at 100.
# The two parts add up to the note exactly. The note is worth more than the
# floor (the option cannot be worth less than nothing) and more than the
# shares it converts into today (parity), since it also pays coupons.
bond = hlx.products.fixed_rate_bond(
    "USD", ISSUE, MATURITY, coupon=COUPON, frequency=hlx.dates.Frequency.SemiAnnual, day_count=hlx.dates.DayCountFraction.Thirty360
)
call = hlx.products.equity_option(
    "NWND", "USD", strike=100.0 / RATIO, expiry=MATURITY, kind=hlx.products.OptionKind.Call, quantity=RATIO
)
floor, option = bond.npv(market), call.npv(market)
parity = RATIO * SPOT
print(f"bond floor {floor:.6f} + conversion option {option:.6f} = {floor + option:.6f}")
print(f"parity {parity:.2f}; premium over parity {value - parity:.6f}")
assert abs(floor + option - value) < 1e-9, "bond floor + call = convertible"
assert value > floor and value > parity

# --- 4. The conversion ratio ---------------------------------------------------
# More shares per 100 of face means a lower conversion price and more shares
# on conversion, so the note is worth more. At 0.8 shares the conversion price
# is 125; at 1.25 shares it is 80, below today's spot.
ratios = (0.8, 1.0, 1.25)
by_ratio = [convertible(ratio).npv(market) for ratio in ratios]
for ratio, worth in zip(ratios, by_ratio):
    print(f"  ratio {ratio:.2f} (conversion price {100.0 / ratio:.2f}): {worth:.6f}")
assert all(a < b for a, b in zip(by_ratio, by_ratio[1:])), "value rises with the ratio"
assert by_ratio[1] == value

# --- 5. The share price --------------------------------------------------------
# Move the share and mark again. The note rises with it. Far below the
# conversion price the option is worth almost nothing and the note sits on its
# bond floor, which does not move with the share. Far above, the holder is
# sure to convert, and the note is the shares plus what the bond's coupons and
# principal are worth beyond the strike paid for them: the premium over parity
# shrinks to that.
spots = (20.0, 60.0, SPOT, 120.0, 400.0)
by_spot = [note.npv(marked(spot)) for spot in spots]
for spot, worth in zip(spots, by_spot):
    print(f"  spot {spot:6.2f}: note {worth:.6f}  premium over parity {worth - RATIO * spot:.6f}")
assert all(a < b for a, b in zip(by_spot, by_spot[1:])), "value rises with the share"
assert by_spot[0] - floor < 0.05, "far out of the money the note is its bond floor"
premiums = [worth - RATIO * spot for spot, worth in zip(spots, by_spot)]
assert all(a > b for a, b in zip(premiums, premiums[1:])), "the premium over parity shrinks"
assert all(premium > 0.0 for premium in premiums)

# --- 6. Early conversion with a credit spread ---
lattice = hlx.products.lattice_convertible(
    bond, equity="NWND", conversion_ratio=RATIO, conversion_start=MARKET_DATE,
    credit_spread=0.012, steps=256, calls=[("2029-05-15", 105.0)], puts=[("2028-05-15", 98.0)],
)
print(f"callable convertible {lattice.npv(market):.6f}")

# --- 7. Reprice the credit curve across grids ---
curve = hlx.curves.DiscountCurve.flat(MARKET_DATE, 0.035)
study = hlx.bonds.convertible_risk(
    lattice, curve, SPOT, 0.25, spreads=[(2.0, 0.01), (6.0, 0.015)],
    trigger=105.0, grids=[128, 256, 512],
)
for n, price, cs01 in zip(study["steps"], study["price"], study["cs01"]):
    print(f"steps {n:.0f} price {price:.6f} CS01 {cs01:.6f}")

# --- 8. Book multiple calls and a stepped spread schedule ---
combo = hlx.products.lattice_convertible(
    bond, equity="NWND", conversion_ratio=RATIO, conversion_start=MARKET_DATE,
    dividend_yield=0.023, calls=[("2029-05-15", 105.0), ("2030-05-15", 102.0)],
    puts=[("2028-05-15", 98.0)], spreads=[(1.35, 0.009), (5.0, 0.019)],
    trigger=95.0, protection=0.65,
)
print(f"combined convertible {combo.npv(market):.6f}")
