"""A USD/INR non-deliverable option at the 2 November 2026 close.

What it is
    An NDO is an FX option on a currency that cannot be delivered offshore,
    settled in cash in dollars. A USD call/INR put protects an offshore holder
    of rupee assets against the rupee weakening past the strike: at expiry the
    RBI reference rate is read, and if it is above the strike the holder
    receives the difference on the notional, converted into dollars at that
    same fixing. No rupee ever changes hands.

Convention
    The terms are the market's NDF terms (template `INR-USD-NDO`): the option
    expires on the fixing date an NDF of the same tenor fixes on, two Mumbai
    business days before the settlement date, and pays on the settlement
    date. Notional is in dollars, strike in rupees per dollar. A call pays
    N x max(fixing - K, 0) / fixing dollars. The option reads the offshore
    forward (rupees under dollar collateral, from NDF outrights) and the pair's
    smile, quoted, like any FX smile, as ATM vol, 25-delta risk reversal and
    25-delta butterfly per expiry. USD/INR risk reversals are positive: dollar
    calls are bid, because the rupee tends to fall in jumps.

What it shows
    1. the NDF market and the USD/INR smile;
    2. a three-month USD call drafted from its template: one fixing, on the
       NDF's fixing date, and the offshore forward;
    3. its value by hand: Black-76 in rupees on the offshore forward,
       converted into dollars at that forward and discounted in dollars;
    4. a deliverable option on the same dates reads the onshore forward and is
       another trade;
    5. a call less a put at one strike is the NDF at that strike;
    6. once its fixing prints the payoff is pinned: the call pays its
       intrinsic value and the put nothing.

Market
    `USD_SOFR_CLOSE` (made-up par closes) from the shared `market` module.
    The rupee curves, outrights, spot, smile and RBI print below are made-up
    data for illustration, not a market record; so are the trade terms.

Run (from examples/python)
    python -m fx.ndo
    cargo run -p helixio-examples --example fx-ndo
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: USD/INR spot, the onshore
# MIBOR OIS curve, the offshore NDF outrights, the smile as (expiry, ATM vol,
# 25-delta risk reversal, 25-delta butterfly), and the RBI reference rate of
# Friday 30 October.
USD_INR_SPOT = 88.40
INR_ONSHORE = {"INR-MIBOR-OIS": {"1Y": 0.0565, "2Y": 0.0572, "5Y": 0.0590}}
INR_OFFSHORE = {"INR-USD-NDF": {"1M": 88.58, "3M": 88.93, "6M": 89.46, "1Y": 90.52, "2Y": 92.60}}
USDINR_SMILE = [
    (dt.date(2026, 12, 2), 0.0420, 0.0060, 0.0018),
    (dt.date(2027, 2, 2), 0.0450, 0.0070, 0.0021),
    (dt.date(2027, 5, 4), 0.0480, 0.0080, 0.0024),
    (dt.date(2027, 11, 2), 0.0510, 0.0090, 0.0027),
]
RBI_PRINT = ("FX-USDINR", dt.date(2026, 10, 30), 88.31)

# Made-up trade terms: a three-month USD call/INR put on 10 million dollars
# struck at 89.50, settling Thursday 4 February 2027 (three months from spot).
NOTIONAL = 10_000_000.0
STRIKE = 89.50
SETTLES = dt.date(2027, 2, 4)

# --- 1. The NDF market and the smile -------------------------------------------
# Dollars from the SOFR close; rupees onshore from MIBOR swaps and offshore,
# under dollar collateral, from the NDF outrights; the spot; and one smile per
# expiry for the pair.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_recipe_quotes("INR", INR_ONSHORE)
    .with_fx_rates([("USD", "INR", USD_INR_SPOT)])
    .with_recipe_quotes("INR-CSA-USD", INR_OFFSHORE)
    .with_fx_vols(hlx.vols.FxVolSurface("USD", "INR", MARKET_DATE, USDINR_SMILE))
)
print("market holds:", market.contents())


def resolved(option):
    """What the option resolved to: forward, strike, vol and years to expiry."""
    d = option.diagnostics(market)
    return d.forward, d.strike, d.vol, d.expiry_years


# --- 2. Draft from the template ------------------------------------------------
# The NDO template drafts from the NDF terms: the three-month option expires
# on the fixing date of the three-month NDF and settles on its value date. It
# needs one input from the past, that fixing. Its forward is the offshore
# forward to the settlement date: the 3M outright on the sheet.
ndo = hlx.templates.get("INR-USD-NDO")
call = ndo.ndo(MARKET_DATE, "3M", notional=NOTIONAL, strike=STRIKE, kind=hlx.products.OptionKind.Call)
[(fixing_key, fixing_date)] = call.fixings_needed(SETTLES)
forward, strike, vol, years = resolved(call)
print(f"fixes {fixing_key} on {fixing_date}; offshore forward {forward:.4f}, vol {vol:.4%}")
ndf_fixing = hlx.templates.get("INR-USD-NDF").ndf(MARKET_DATE, "3M", notional=NOTIONAL, forward_rate=STRIKE)
assert call.fixings_needed(SETTLES) == ndf_fixing.fixings_needed(SETTLES), "the NDF's fixing"
assert abs(forward - INR_OFFSHORE["INR-USD-NDF"]["3M"]) < 1e-6
assert strike == STRIKE

# --- 3. Its value by hand ------------------------------------------------------
# In rupees per dollar of notional the call is worth Black-76 on the offshore
# forward. The payoff is converted into dollars at the fixing itself, and on
# the offshore forward that conversion is division by the forward: so the
# dollar value is N x Black76(F, K, vol, t) / F, discounted on the dollar curve
# to the settlement date.
p_usd = market.discount_factor("USD", SETTLES)
npv = call.npv(market)
by_hand = NOTIONAL * p_usd * hlx.models.black76(forward, strike, vol, years, hlx.products.OptionKind.Call) / forward
print(f"USD call 89.50: {npv:,.2f} USD (by hand {by_hand:,.2f})")
assert abs(npv - by_hand) < 1e-6

# --- 4. The deliverable option is another trade --------------------------------
# A deliverable USD call on the same dates exchanges rupees, so it reads the
# onshore forward (the MIBOR curve), values in rupees, its quote currency, and
# is worth something else, even converted into dollars at today's rate. The
# gap is the onshore-offshore basis the NDF market exists to price.
deliverable = hlx.products.fx_option(
    "USD", "INR", base_amount=NOTIONAL, kind=hlx.products.OptionKind.Call, expiry=fixing_date, value_date=SETTLES, strike=STRIKE
)
onshore = resolved(deliverable)[0]
in_dollars = deliverable.npv(market) / market.fx_rate_today("USD", "INR")
print(f"deliverable: onshore forward {onshore:.4f}, {deliverable.npv(market):,.0f} INR (~{in_dollars:,.0f} USD)")
assert abs(onshore - forward) > 0.01
assert abs(in_dollars - npv) > 1.0

# --- 5. Call less put is the NDF -----------------------------------------------
# Long the call and short the put at one strike pays N x (fixing - K) / fixing
# dollars whatever the fixing: the NDF struck at K. All three settle and value
# in dollars, so the two sides compare as they stand.
put = ndo.ndo(MARKET_DATE, "3M", notional=NOTIONAL, strike=STRIKE, kind=hlx.products.OptionKind.Put)
print(f"call - put {npv - put.npv(market):,.2f}; NDF at {STRIKE} {ndf_fixing.npv(market):,.2f}")
assert abs((npv - put.npv(market)) - ndf_fixing.npv(market)) < 1e-6

# --- 6. Pinned once the fixing prints ------------------------------------------
# A one-month 88.00 call and put fixed on Friday 30 October and settle on
# Tuesday 3 November. Without the print they refuse to value. With it the
# exercise decision is made: the rupee fixed weaker than 88.00, so the call
# pays N x (88.31 - 88.00) / 88.31 dollars, discounted a day, and the put
# expired worthless.
def fixed_option(kind):
    return hlx.products.fx_option(
        "USD", "INR", base_amount=NOTIONAL, kind=kind, expiry=RBI_PRINT[1], value_date=dt.date(2026, 11, 3),
        strike=88.00, settlement_index="FX-USDINR", fixing_date=RBI_PRINT[1], settlement_currency="USD",
    )


try:
    fixed_option(hlx.products.OptionKind.Call).npv(market)
except hlx.MissingMarketInputError as refused:
    print("without the print:", refused)
else:
    raise AssertionError("an NDO past its fixing must refuse to value without the print")
fixed = market.with_fixings([RBI_PRINT])
pinned = fixed_option(hlx.products.OptionKind.Call).npv(fixed)
intrinsic = NOTIONAL * (RBI_PRINT[2] - 88.00) / RBI_PRINT[2] * market.discount_factor("USD", dt.date(2026, 11, 3))
print(f"fixed at {RBI_PRINT[2]}: call {pinned:,.2f} (intrinsic {intrinsic:,.2f}), put {fixed_option(hlx.products.OptionKind.Put).npv(fixed):.2f}")
assert abs(pinned - intrinsic) < 1e-6
assert fixed_option(hlx.products.OptionKind.Put).npv(fixed) == 0.0
