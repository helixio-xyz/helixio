"""A EURIBOR zero-coupon swap at the 2 November 2026 close, in six steps.

What it is
    A zero-coupon swap (ZCS) exchanges two single payments at maturity: the
    fixed payer pays a fixed rate compounded over the whole life, the floating
    payer pays EURIBOR 3M compounded quarter by quarter over the same life.
    Nothing changes hands in between. Pension funds and insurers use it to
    hedge a single long-dated liability; on a dealer's book it is the cleanest
    way to see compounding, because the coupons never leave the trade.

Convention
    EUR-EURIBOR-3M-ZCS: spot is two TARGET business days after the trade date.
    The fixed side accrues on 1/1, one year fraction per whole year, so the
    payment is N x ((1 + K)^years - 1). The floating side compounds each
    quarter's EURIBOR 3M fixing on Act/360, N x (prod(1 + L_i tau_i) - 1), and
    each quarter fixes two TARGET days before it starts. Both payments fall on
    the same (adjusted) maturity date and are netted.

What it shows
    1. a EUR market marked from the close, with the EURIBOR 3M curve;
    2. a seven-year zero-coupon swap, and payer = - receiver;
    3. one payment per side: each amount rebuilt from its rates, and the rows'
       present values summing to the value;
    4. struck at its par rate the swap is worth nothing; above par the payer
       loses, and the value falls as the fixed rate rises;
    5. the fixed side on its own: compounded against simple accrual, and the
       compounded leg is the swap's own fixed payment;
    6. a parallel move of the quote sheet: a payer gains when rates rise.

Market
    `EUR_CLOSE` (made-up €STR OIS and EURIBOR 3M swap closes) from the shared
    `market` module. The trade terms below are made up for illustration.

Run (from examples/python)
    python -m rates.zero_coupon_swap
    cargo run -p helixio-examples --example rates-zero_coupon_swap
"""

import helixio as hlx
from market import EUR_CLOSE, MARKET_DATE

NOTIONAL = 25e6
RATE = 0.0265  # the fixed rate the client asked for, in decimal: 2.65%
TENOR = "7Y"


def zcs(rate, side=hlx.products.Side.Payer):
    """A seven-year EURIBOR zero-coupon swap from spot, paying `rate` fixed
    unless `receiver`."""
    return hlx.templates.get("EUR-EURIBOR-3M-ZCS").zero_coupon_swap(
        MARKET_DATE, TENOR, notional=NOTIONAL, fixed_rate=rate, side=side
    )


# --- 1. Mark the EUR market ----------------------------------------------------
# The EUR recipe builds two curves from the close: €STR OIS discounts every
# EUR cashflow collateralised in EUR cash (and projects €STR), and the EURIBOR
# 3M swaps then calibrate a separate projection curve for EURIBOR 3M, solved
# on top of the €STR discounting. A EURIBOR trade needs both: the projection
# curve sets the floating amounts, the discount curve sets what they are worth.
market = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("EUR", EUR_CLOSE)
print("market holds:", market.contents())
assert ("projection", "EUR-EURIBOR-3M") in market.contents()

# --- 2. Book a seven-year zero-coupon swap -------------------------------------
# Paying 2.65% compounded for seven years against EURIBOR 3M compounded. The
# template dates the trade (spot, maturity, roll) from the close. Payer and
# receiver are the same contract seen from the two sides, so their values are
# exact negatives of each other.
payer = zcs(RATE)
receiver = zcs(RATE, side=hlx.products.Side.Receiver)
dates = dict(payer.contract_dates())
par = payer.par_rate(market)
npv = payer.npv(market)
print(f"effective {dates['effective']}  maturity {dates['maturity']}")
print(f"par rate {par:.5%}   payer at {RATE:.2%}: {npv:,.2f}")
assert receiver.npv(market) == -npv, "payer = - receiver"
assert (npv > 0.0) == (RATE < par), "paying below par is worth something, above par it costs"

# --- 3. One payment per side -----------------------------------------------------
# The records show the fixed coupon, the quarterly EURIBOR periods that
# compound into the floating payment, and one settlement row per side: the
# only cash that ever moves. The fixed payment is the rate compounded over the
# 1/1 year count; the floating payment is the product of the quarterly
# growth factors less one. Both settle on the maturity date at the same
# discount factor, and the settlement rows' present values are the value.
table = payer.cashflow_records(market)
print(table)
rows = table.to_dict()
settled = [i for i, kind in enumerate(rows["kind"]) if kind == "Settlement"]
fixed = rows["kind"].index("Fixed")
years = rows["year_fraction"][fixed]
growth = 1.0
for kind, rate, tau in zip(rows["kind"], rows["rate"], rows["year_fraction"]):
    if kind == "Ibor":
        growth *= 1.0 + rate * tau
fixed_pay, float_pay = (rows["amount"][i] for i in settled)
print(f"fixed pays {fixed_pay:,.2f} over {years:.0f} years; EURIBOR pays {float_pay:,.2f}")
assert abs(fixed_pay - NOTIONAL * ((1.0 + RATE) ** years - 1.0)) < 1e-6
assert abs(float_pay - NOTIONAL * (growth - 1.0)) < 1e-4
assert rows["payment_date"][settled[0]] == rows["payment_date"][settled[1]] == dates["maturity"]
assert abs(sum(rows["pv"][i] for i in settled) - npv) < 1e-6, "the rows' present values are the value"

# --- 4. Struck at par -------------------------------------------------------------
# The par rate is the fixed rate whose compounded payment equals the projected
# floating payment, so the swap struck there is worth nothing. A fixed payer
# is short the fixed rate: every basis point more he pays costs him, so the
# value falls as the strike rises, through zero at par.
at_par = zcs(par)
print(f"at par {at_par.npv(market):.6f}")
assert abs(at_par.npv(market)) < 1e-6
ladder = [zcs(par + shift).npv(market) for shift in (-0.0050, -0.0010, 0.0, 0.0010, 0.0050)]
print("payer value from par - 50bp to par + 50bp:", [f"{v:,.0f}" for v in ladder])
assert all(a > b for a, b in zip(ladder, ladder[1:])), "value falls as the fixed rate rises"

# --- 5. The fixed side on its own ----------------------------------------------
# What makes a leg zero-coupon is how it accumulates, not its coupon. On 1/1
# measured year by year the leg counts one year per year, and compounding it
# gives N((1+K)^n - 1): exactly the swap's fixed payment. Simple accrual,
# N K n, pays less, the interest-on-interest a compounded leg earns and a
# simple one does not. The difference is real money a term sheet must name.
legs = {
    how: hlx.legs.accumulated_fixed_leg(
        "EUR", dates["effective"], dates["maturity"], notional=NOTIONAL, fixed_rate=RATE,
        day_count=hlx.dates.DayCountFraction.OnePerPeriod, discount="EUR", accrual_compounding=how, frequency=hlx.dates.Frequency.Annual,
    )
    for how in ("Compounded", "Simple")
}
paid = {}
for how, leg in legs.items():
    records = leg.cashflow_records(market).to_dict()
    paid[how] = records["amount"][records["kind"].index("Settlement")]
print(f"compounded leg pays {paid['Compounded']:,.2f}; simple pays {paid['Simple']:,.2f}")
assert abs(paid["Compounded"] - fixed_pay) < 1e-6, "the compounded leg is the swap's fixed side"
assert abs(paid["Simple"] - NOTIONAL * RATE * years) < 1e-6
assert paid["Compounded"] > paid["Simple"], "compounding earns interest on interest"

# --- 6. A parallel move of the quotes ----------------------------------------
# Move every quote on the EUR sheet up 10bp and mark again. The projected
# EURIBOR payment grows while the fixed payment is set, so the payer gains;
# the receiver loses the same. The ZCS's whole risk sits at maturity, which is
# why its rate sensitivity is larger than a coupon swap's of the same tenor.
shifted = {
    template: {tenor: quote + 0.0010 for tenor, quote in quotes.items()}
    for template, quotes in EUR_CLOSE.items()
}
up = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("EUR", shifted)
pnl = payer.npv(up) - npv
print(f"+10bp on every EUR quote: payer P&L {pnl:,.2f}")
assert pnl > 0.0, "a payer gains when rates rise"
assert abs((receiver.npv(up) + npv) + pnl) < 1e-6, "and the receiver loses the same"
