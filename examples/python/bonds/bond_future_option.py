"""An option on the 10-year note future at the 2 November 2026 close.

What it is
    A listed option to go long (call) or short (put) one Treasury note future
    at a strike price. It is how a rates desk buys convexity on the long end
    without touching the cash bonds: the option's underlying is the future's
    quoted price, and the option lives and dies on the exchange.

Convention
    CBOT 10-year note options (template `CBOT-OZN`): one option on one
    $100,000 future, premium quoted per 100, so one point is $1,000. A month's
    option expires on the last Friday at least two business days before the
    last business day of the month before the future's delivery month, and
    exercises into the quarterly future that month rolls into. CBOT premiums
    are paid up front, so the value is Black-76 on the futures price
    discounted to expiry, and the option is American: early exercise is worth
    a non-negative premium (Barone-Adesi-Whaley). Eurex and ICE margin their
    option premiums like futures instead: nothing is paid up front, the value
    is undiscounted, and early exercise adds nothing.

What it shows
    1. the market an option reads: the curve, the future's price, its vol;
    2. Black-76 on the futures price, discounted to expiry;
    3. put-call parity on the future, and the early-exercise premium;
    4. a strip of strikes: calls cheapen and puts dearen as the strike rises;
    5. the same option futures-style: undiscounted, no early exercise;
    6. a position: contracts scale it, selling reverses it.

Limitations
    `BondFutureOption` is partial. It values off the quoted futures price, so
    its futures delta does not net with `BondFuturePosition`'s curve delta;
    there is no smile model (the surface is read sticky-strike); ICE lists no
    weekly gilt option, so an ICE weekly is a stated expiry; Eurex's weekly
    future is read as the next monthly option's; and an ICE monthly expiry on a
    holiday is refused rather than rolled.

Market
    `USD_SOFR_CLOSE` (made-up SOFR OIS par closes) from the shared `market`
    module. The March 2027 futures price (112.40) and the flat 5.5% option
    vol are made-up data for illustration, not a market record.

Run (from examples/python)
    python -m bonds.bond_future_option
    cargo run -p helixio-examples --example bonds-bond_future_option
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: the March 2027 10-year
# note future at 112.40, a flat 5.5% lognormal price vol on its options, and a
# call struck at 112.50 (a little out of the money).
CONTRACT = "CBOT-ZN-2027-03"
FUTURES_PRICE = 112.40
VOL = 0.055
STRIKE = 112.50
POINT = 1_000.0  # dollars per point per contract
SEEN = ("futures_price", "vol", "time", "discount", "european", "early_exercise")


def diagnosed(option):
    """The option's pricing inputs and parts, per 100, as a dict."""
    seen = option.diagnostics(market)
    return {
        "futures_price": seen.futures_price,
        "vol": seen.vol,
        "time": seen.time,
        "discount": seen.discount,
        "european": seen.european,
        "early_exercise": seen.early_exercise,
    }


# --- 1. The market an option reads -------------------------------------------
# Three things: the SOFR curve (to discount a paid premium from expiry), the
# future's quoted settlement price (the option's underlying, read as it
# trades, not rebuilt from the cheapest-to-deliver), and the option vol
# surface keyed by the same listed contract. The March option month exercises
# into the March future and expires in February.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_future_price(CONTRACT, FUTURES_PRICE)
    .with_future_option_vols(CONTRACT, hlx.vols.FutureOptionVolSurface.flat(MARKET_DATE, VOL))
)
call = hlx.products.bond_future_option_from_template("CBOT-OZN", 2027, 3, strike=STRIKE)
put = hlx.products.bond_future_option_from_template("CBOT-OZN", 2027, 3, strike=STRIKE, kind=hlx.products.OptionKind.Put)
print(f"future   {CONTRACT} at {market.future_price(CONTRACT):.4f}")
print(f"options  CBOT-OZN March 2027, struck at {STRIKE:.2f}")
assert market.future_price(CONTRACT) == FUTURES_PRICE

# --- 2. Black-76 on the futures price ----------------------------------------
# A future costs nothing to enter, so its price is already the forward: the
# European value is Black-76 on it with no carry, and because CBOT premiums
# are paid today for a payoff at expiry, it is discounted from expiry on the
# collateral curve. Time runs on ACT/365 Fixed from the close.
seen = diagnosed(call)
for field in SEEN:
    print(f"{field:16s} {seen[field]:.6f}")
black = hlx.models.black76(seen["futures_price"], STRIKE, seen["vol"], seen["time"], hlx.products.OptionKind.Call)
assert seen["european"] == black * seen["discount"]
assert 0.0 < seen["discount"] < 1.0
assert seen["futures_price"] == FUTURES_PRICE and seen["vol"] == VOL

# --- 3. Put-call parity, and early exercise ----------------------------------
# On a future, long a call and short a put at one strike is a long future
# struck at that strike, paid at expiry: C - P = D (F - K). American exercise
# can only add value, so the early-exercise part is never negative, and the
# booked value per contract is (European + early exercise) x $1,000.
other = diagnosed(put)
parity = seen["european"] - other["european"]
value = call.npv(market)
print(f"call - put        {parity:.6f}  against D (F - K) {seen['discount'] * (FUTURES_PRICE - STRIKE):.6f}")
print(f"early exercise    {seen['early_exercise']:.6f} call, {other['early_exercise']:.6f} put")
print(f"value, 1 contract {value:,.2f}")
assert abs(parity - seen["discount"] * (FUTURES_PRICE - STRIKE)) < 1e-12
assert seen["early_exercise"] >= 0.0 and other["early_exercise"] >= 0.0
assert abs(value - (seen["european"] + seen["early_exercise"]) * POINT) < 1e-9

# --- 4. A strip of strikes ---------------------------------------------------
# Strikes are listed in quarter points. Across them a call loses value and a
# put gains it, and at every strike parity holds on the European parts: the
# vol and the discount are the same for all of them on a flat surface.
print("strike     call      put")
strip = []
for strike in (111.50, 112.00, 112.50, 113.00, 113.50):
    c = diagnosed(hlx.products.bond_future_option_from_template("CBOT-OZN", 2027, 3, strike=strike))
    p = diagnosed(hlx.products.bond_future_option_from_template("CBOT-OZN", 2027, 3, strike=strike, kind=hlx.products.OptionKind.Put))
    strip.append((c["european"], p["european"]))
    print(f"{strike:7.2f}  {c['european']:7.4f}  {p['european']:7.4f}")
    assert abs((c["european"] - p["european"]) - c["discount"] * (FUTURES_PRICE - strike)) < 1e-12
assert all(a[0] > b[0] and a[1] < b[1] for a, b in zip(strip, strip[1:])), "calls cheapen, puts dearen"

# --- 5. The same option, futures-style ----------------------------------------
# Booked like a Eurex or ICE option: the premium is margined daily like the
# future, so nothing is paid up front and nothing is discounted, and since an
# unpaid premium earns no interest there is no reason to exercise early.
margined = hlx.products.bond_future_option(
    CONTRACT, dt.date(2027, 2, 19), strike=STRIKE, currency="USD", premium_style=hlx.products.PremiumStyle.FuturesStyle
)
style = diagnosed(margined)
print(f"futures-style     discount {style['discount']:.6f}  european {style['european']:.6f}")
assert style["discount"] == 1.0 and style["early_exercise"] == 0.0
assert abs(style["european"] - black) < 1e-12, "Black-76, undiscounted"
assert style["european"] > seen["european"]

# --- 6. A position -------------------------------------------------------------
# Ten calls bought: ten times one. Ten sold: the same value with the sign
# reversed.
ten = hlx.products.bond_future_option_from_template("CBOT-OZN", 2027, 3, strike=STRIKE, contracts=10.0)
sold = hlx.products.bond_future_option_from_template("CBOT-OZN", 2027, 3, strike=STRIKE, contracts=10.0, position=hlx.products.Position.Short)
print(f"10 long           {ten.npv(market):,.2f}")
print(f"10 short          {sold.npv(market):,.2f}")
assert abs(ten.npv(market) - 10.0 * value) < 1e-6
assert sold.npv(market) == -ten.npv(market)
