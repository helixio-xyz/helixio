"""An ATM straddle and a 25-delta strangle on EUR/USD, at the 2 November 2026 close.

What it is
    A straddle is a call and a put at one strike; a strangle a put below and a
    call above. Both are bets on how far EUR/USD moves, not which way: the
    holder is long volatility. They are also how the FX options market quotes
    its smile: the ATM vol is the price of the delta-neutral straddle, and the
    25-delta butterfly is read off the 25-delta strangle.

Convention
    The ATM straddle is struck at the delta-neutral strike (DNS): where the
    call's and the put's deltas cancel, so the package carries no spot risk at
    inception. For spot delta, premium unadjusted, that strike is
    F x exp(vol^2 t / 2), a touch above the forward. The 25-delta strangle is
    the 25-delta put and the 25-delta call. A strategy trades as one ticket
    and is quoted on one vol: the single flat vol at which both legs together
    are worth the package's price.

What it shows
    1. one statement to a market carrying a three-month EUR/USD smile;
    2. the ATM straddle at the delta-neutral strike: worth its two legs, and
       their deltas cancel;
    3. the straddle's one-vol quote is the ATM vol;
    4. the 25-delta strangle: worth its legs, cheaper than the straddle, and
       its one-vol quote sits above ATM by about the butterfly; priced on a
       flat smile at that vol it is worth what it was;
    5. a strategy is two options on one pair: legs on two pairs are refused.

Market
    `USD_SOFR_CLOSE`, `EUR_CLOSE`, `GBP_CLOSE` (made-up par closes) and
    `FX_SPOTS` (made-up spots) from the shared `market` module. The EUR/USD
    smile below is made-up data for illustration, not a market record; so are
    the trade terms. Gap: `straddle` also takes two European swaptions in one
    currency; that use belongs with the rates options and is not shown here.

Run (from examples/python)
    python -m fx.straddle_and_strangle
    cargo run -p helixio-examples --example fx-straddle_and_strangle
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, FX_SPOTS, GBP_CLOSE, MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: the three-month EUR/USD
# smile, ATM vol 7.20%, 25-delta risk reversal -0.55%, butterfly 0.19%.
EXPIRY, DELIVERY = dt.date(2027, 2, 2), dt.date(2027, 2, 4)
ATM, RR, BF = 0.0720, -0.0055, 0.0019
# Made-up trade terms: 30 million euros a leg.
NOTIONAL = 30_000_000.0

# --- 1. Mark the market and the smile ------------------------------------------
# The rates give each option its forward; the one-expiry surface its vol.
rates = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_recipe_quotes("EUR", EUR_CLOSE)
    .with_recipe_quotes("GBP", GBP_CLOSE)
    .with_fx_rates(FX_SPOTS)
)
market = rates.with_fx_vols(hlx.vols.FxVolSurface("EUR", "USD", MARKET_DATE, [(EXPIRY, ATM, RR, BF)]))


def option(kind, **strike):
    """A three-month EUR `kind` on the notional, struck by `strike`."""
    return hlx.products.fx_option(
        "EUR", "USD", base_amount=NOTIONAL, kind=kind, expiry=EXPIRY, value_date=DELIVERY, **strike
    )


# --- 2. The ATM straddle at the delta-neutral strike ---------------------------
# Place the strike where the legs' spot deltas cancel, from the forward and the
# ATM vol. The straddle is no more than its two legs, so its value is theirs
# added; and at this strike the call's delta and the put's delta sum to zero:
# a straddle buyer starts with no view on direction.
probe = option(hlx.products.OptionKind.Call, strike=1.15).diagnostics(market)
forward, years = probe.forward, probe.expiry_years
dns = hlx.vols.atm_delta_neutral_strike(forward, ATM, years, hlx.vols.DeltaConvention.Spot)
call, put = option(hlx.products.OptionKind.Call, strike=dns), option(hlx.products.OptionKind.Put, strike=dns)
straddle = hlx.products.straddle(call, put)
legs = call.npv(market) + put.npv(market)
net_delta = call.diagnostics(market).delta + put.diagnostics(market).delta
print(f"forward {forward:.6f}  DNS strike {dns:.6f}")
print(f"ATM straddle {straddle.npv(market):,.2f} USD; its legs {legs:,.2f}; net delta {net_delta:+.2e}")
assert abs(straddle.npv(market) - legs) < 1e-9
assert dns > forward, "the delta-neutral strike sits above the forward"
assert abs(net_delta) < 1e-12

# --- 3. Quoted on one vol ------------------------------------------------------
# A strategy's quote is the one flat vol that reprices both legs to the
# package's value. Both legs of the DNS straddle read the ATM node, so the
# straddle quotes the ATM vol: that is what "ATM vol" means on an FX screen.
straddle_vol = straddle.implied_vol(market)
print(f"straddle quoted at {straddle_vol:.4%} (ATM {ATM:.4%})")
assert abs(straddle_vol - ATM) < 1e-8

# --- 4. The 25-delta strangle --------------------------------------------------
# The 25-delta put and the 25-delta call, each struck where its delta is 0.25
# on the smile, and confirmed at those strikes once dealt. Both are out of the
# money, so the strangle costs less than the straddle. Quoted on one vol it
# sits above ATM by about the butterfly: the wings are dearer than the centre,
# which is what the butterfly measures. Priced on a smile flat at that one
# vol, the strangle at its dealt strikes is worth what it was.
low = option(hlx.products.OptionKind.Put, delta=0.25).diagnostics(market).strike
high = option(hlx.products.OptionKind.Call, delta=0.25).diagnostics(market).strike
strangle = hlx.products.straddle(option(hlx.products.OptionKind.Put, strike=low), option(hlx.products.OptionKind.Call, strike=high))
strangle_vol = strangle.implied_vol(market)
flat = rates.with_fx_vols(hlx.vols.FxVolSurface("EUR", "USD", MARKET_DATE, [(EXPIRY, strangle_vol, 0.0, 0.0)]))
wings = option(hlx.products.OptionKind.Put, strike=low).npv(market) + option(hlx.products.OptionKind.Call, strike=high).npv(market)
print(f"25-delta strangle {low:.4f}/{high:.4f}: {strangle.npv(market):,.2f} USD; its legs {wings:,.2f}")
print(f"strangle quoted at {strangle_vol:.4%}: ATM + {(strangle_vol - ATM) * 1e4:.1f}bp (butterfly {BF * 1e4:.1f}bp)")
assert low < dns < high
assert abs(strangle.npv(market) - wings) < 1e-9
assert strangle.npv(market) < straddle.npv(market)
assert ATM < strangle_vol < ATM + 2.0 * BF
assert abs(strangle.npv(flat) - strangle.npv(market)) < 1e-4

# --- 5. Legs on two pairs are refused ------------------------------------------
# A strategy's two options read one market: one pair, one smile, one quote.
# A EUR/USD call and a GBP/USD put are two trades, and booking them as one
# strategy is refused.
cable_put = hlx.products.fx_option(
    "GBP", "USD", base_amount=NOTIONAL, kind=hlx.products.OptionKind.Put, expiry=EXPIRY, value_date=DELIVERY, strike=1.30
)
try:
    hlx.products.straddle(call, cable_put)
except ValueError as refused:
    print("EUR/USD call with a GBP/USD put:", refused)
else:
    raise AssertionError("options on two pairs are not one strategy")
