"""A swaption on a EURIBOR 6M against 3M basis swap at the 2 November 2026 close, in six steps.

What it is
    A float-float swaption is the right, on one date, to enter a tenor basis
    swap: receive EURIBOR 6M plus a fixed spread and pay EURIBOR 3M, or the
    reverse. The spread written into the swap is the strike. The holder
    exercises when the market's fair spread for the same swap has moved to his
    advantage. Banks use it to hedge the basis between the two tenors, which a
    plain swaption on a fixed rate does not see.

Convention
    EUR-EURIBOR-6M-3M-SWAPTION: the underlying is the EUR-EURIBOR-6M-3M-BASIS
    swap, semiannual EURIBOR 6M plus the spread against quarterly EURIBOR 3M
    flat, both on Act/360 and discounted on €STR. The option is European and
    settles into the swap with no premium at exercise. It is priced with the
    Bachelier (normal) formula on the fair spread: the volatility is the
    annual standard deviation of that spread in decimal (0.0010 is 10bp a
    year), a term of the trade, and time runs on Act/365F to expiry. Receiving
    the spread leg is a put on the fair spread; paying it is a call.

What it shows
    1. a EUR market marked from the close, with a EURIBOR 6M curve solved on
       top of it;
    2. the forward basis swap: its fair spread, and worth nothing struck there;
    3. the right to receive the spread leg, and its dates;
    4. receiver less payer is the forward swap;
    5. with no volatility the option is the swap's value where positive, and
       the value rises with volatility;
    6. the value by hand: the spread annuity times Bachelier.

Limitations
    The volatility is one number written on the trade, not read from a
    surface held on the market. Exercise is European and physical only.

Market
    `EUR_CLOSE` (made-up €STR OIS and EURIBOR 3M swap closes) from the shared
    `market` module. The EURIBOR 6M swap closes, the option's terms and its
    volatility are made-up data for illustration, not a market record.

Run (from examples/python)
    python -m rates.float_float_swaption
    cargo run -p helixio-examples --example rates-float_float_swaption
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, MARKET_DATE

# Made-up data for illustration, not a market record: EURIBOR 6M swap closes,
# some 8bp to 11bp above the 3M swaps on the shared sheet.
EURIBOR_6M_CLOSE = {
    "1Y": 0.02642,
    "2Y": 0.02625,
    "3Y": 0.02648,
    "5Y": 0.02731,
    "7Y": 0.02823,
    "10Y": 0.02957,
}
# Made-up terms: an option expiring Tuesday 2 November 2027 into a five-year
# swap from Thursday 4 November 2027, on 50 million, struck at minus 8bp on
# the 6M leg, with a basis volatility of 15bp a year.
EXPIRY, EFFECTIVE, TERMINATION = dt.date(2027, 11, 2), dt.date(2027, 11, 4), dt.date(2032, 11, 4)
NOTIONAL, STRIKE, VOL = 50e6, -0.0008, 0.0015


def basis_swap(spread):
    """The forward swap: receive EURIBOR 6M plus `spread`, pay EURIBOR 3M."""
    return hlx.templates.get("EUR-EURIBOR-6M-3M-BASIS").tenor_basis_swap(
        EFFECTIVE, TERMINATION, notional=NOTIONAL, spread=spread
    )


def swaption(vol=VOL, direction=hlx.legs.Direction.Receive, strike=STRIKE):
    """The right to enter that swap at `strike`, receiving the spread leg
    unless told otherwise."""
    return hlx.templates.get("EUR-EURIBOR-6M-3M-SWAPTION").float_float_swaption(
        EXPIRY, EFFECTIVE, TERMINATION,
        notional=NOTIONAL, spread=strike, normal_vol=vol, direction=direction,
    )


# --- 1. Mark the EUR market, with a EURIBOR 6M curve ---------------------------
# The EUR recipe builds the €STR discount curve and the EURIBOR 3M projection
# curve from the close. It builds no 6M curve, so that one is solved by hand:
# one calibration instrument per 6M swap quote, discounted on the recipe's €STR curve, then
# filed as the EURIBOR 6M projection. The basis swap reads all three.
base = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("EUR", EUR_CLOSE)
calibration_instruments = hlx.calibration.par_calibration_instruments("EUR-EURIBOR-6M-IRS", MARKET_DATE, EURIBOR_6M_CLOSE)
six_month = hlx.calibration.curve(MARKET_DATE, calibration_instruments, discount=base.curve("discount(EUR)")).curve()
market = base.with_projection("EUR-EURIBOR-6M", six_month)
print("market holds:", market.contents())
assert ("projection", "EUR-EURIBOR-6M") in market.contents()

# --- 2. The forward basis swap -------------------------------------------------
# EURIBOR 6M sets above EURIBOR 3M compounded, since a six-month loan to a
# bank carries more credit and liquidity risk than two three-month ones. So
# the spread that makes the swap fair is negative on the 6M leg: the 6M
# receiver gives some of the pickup back. Struck at the fair spread the swap
# is worth nothing; struck at minus 8bp the receiver keeps about 2bp a year.
struck = basis_swap(STRIKE)
fair = struck.par_spread(market)
forward_value = struck.npv(market)
print(f"fair spread {fair * 1e4:.4f}bp; struck at {STRIKE * 1e4:.1f}bp the swap is worth {forward_value:,.2f}")
assert fair < 0.0, "the 6M leg gives up spread"
assert abs(basis_swap(fair).npv(market)) < 1e-6, "struck at the fair spread it is worth nothing"
assert forward_value > 0.0, "receiving more than the fair spread is worth something"

# --- 3. Book the right to receive the spread leg -------------------------------
# The option expires two TARGET days before the swap starts, the day its first
# EURIBOR fixings are set. It is worth more than the swap it delivers: the
# holder can walk away if the fair spread has risen above the strike by then.
receiver = swaption()
dates = dict(receiver.contract_dates())
value = receiver.npv(market)
print(f"expiry {dates['expiry']}  effective {dates['effective']}  termination {dates['termination']}")
print(f"right to receive 6M {STRIKE * 1e4:+.1f}bp at {VOL * 1e4:.0f}bp vol: {value:,.2f}")
assert (dates["expiry"], dates["effective"], dates["termination"]) == (EXPIRY, EFFECTIVE, TERMINATION)
assert value > forward_value > 0.0, "the right is worth more than the obligation"

# --- 4. Receiver less payer is the forward swap --------------------------------
# Hold the right to receive the spread leg and sell the right to pay it, at
# one strike. Whatever the fair spread is at expiry, one of the two is
# exercised and the swap is entered: the pair is the forward swap itself, at
# any volatility.
payer = swaption(direction=hlx.legs.Direction.Pay)
gap = value - payer.npv(market)
print(f"payer {payer.npv(market):,.2f}; receiver - payer {gap:,.2f}; forward swap {forward_value:,.2f}")
assert abs(gap - forward_value) < 1e-6, "receiver - payer = forward swap"
at_fair = swaption(strike=fair).npv(market) - swaption(direction=hlx.legs.Direction.Pay, strike=fair).npv(market)
assert abs(at_fair) < 1e-6, "struck at the fair spread the two rights are worth the same"

# --- 5. No volatility, then more of it -----------------------------------------
# If the fair spread cannot move, the holder knows today whether he will
# exercise: the receiver is worth the swap's value (it is positive), the
# payer nothing. Volatility adds the chance of a better outcome with the
# downside cut off, so the value rises with it.
intrinsic = swaption(vol=0.0).npv(market)
print(f"no volatility: receiver {intrinsic:,.2f}, payer {swaption(vol=0.0, direction=hlx.legs.Direction.Pay).npv(market):,.2f}")
assert abs(intrinsic - max(forward_value, 0.0)) < 1e-6
assert swaption(vol=0.0, direction=hlx.legs.Direction.Pay).npv(market) == 0.0
ladder = [swaption(vol=vol).npv(market) for vol in (0.0, 0.0005, 0.0015, 0.0030)]
print("receiver at 0bp, 5bp, 15bp, 30bp vol:", [f"{v:,.0f}" for v in ladder])
assert all(a < b for a, b in zip(ladder, ladder[1:])), "value rises with volatility"

# --- 6. The value by hand ------------------------------------------------------
# The swap's value is linear in its spread, so one more basis point on the
# spread leg is worth the same at any strike: the spread annuity. The swap is
# then annuity x (strike - fair spread), and the option is annuity x a
# Bachelier put on the fair spread, struck at the strike, over the Act/365F
# time to expiry.
annuity = (basis_swap(STRIKE + 0.0001).npv(market) - forward_value) / 0.0001
years = (EXPIRY - MARKET_DATE).days / 365.0
by_hand = annuity * hlx.models.bachelier(fair, STRIKE, VOL, years, hlx.products.OptionKind.Put)
print(f"annuity {annuity:,.2f} per unit of spread; {years:.6f} years to expiry")
print(f"by hand {by_hand:,.2f}; the option {value:,.2f}")
assert abs(annuity * (STRIKE - fair) - forward_value) < 1e-4, "swap = annuity x (strike - fair)"
assert abs(by_hand - value) < 1e-4, "option = annuity x Bachelier"
