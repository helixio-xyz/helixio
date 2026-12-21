"""A EUR/USD option quoted by its delta, at the 2 November 2026 close.

What it is
    A European FX option gives the right, on its expiry date, to exchange the
    base currency for the quote currency at the strike, delivered on the
    delivery date (expiry plus the spot lag). A EUR call/USD put on 20 million
    euros pays off when the euro ends above the strike. Exporters buy them to
    floor what their receivables convert at; macro funds use them to express a
    view with a known maximum loss.

Convention
    The interbank FX options market does not quote strikes or premiums. It
    quotes vols, and it names options by their delta: "the six-month 25-delta
    EUR call" is the call whose spot delta is 0.25, and its vol comes off the
    smile, which each expiry carries as three quotes: the at-the-money vol
    (the delta-neutral straddle), the 25-delta risk reversal (25C vol less
    25P vol: which wing is dearer) and the 25-delta butterfly (the wings'
    average over ATM: how fat the tails are). The premium follows from
    Garman-Kohlhagen, Black-76 on the covered-interest-parity forward to
    delivery, paid in the quote currency (dollars) and discounted on the
    dollar curve. EUR/USD delta here is spot delta, premium unadjusted.

What it shows
    1. one statement from the rate sheets, the spot and the smile to a market;
    2. the smile per expiry, and what its three quotes mean for the wings;
    3. the 25-delta call booked by its delta resolves to a strike above the
       forward, at the 25C vol, with a delta of exactly 0.25;
    4. booked at that strike, it is the same option and prices the same;
    5. Garman-Kohlhagen and spot delta by hand from what it resolved to;
    6. put-call parity: a call less a put at one strike is a forward there;
    7. FX delta and vega from one report, against a spot and a vol bump;
    8. from expiry until delivery an option is the exercised forward.
    9. Compare digital, geometric Asian and quanto premiums by currency.
    10. Read the seasoned arithmetic Asian estimate and standard error.

Market
    `USD_SOFR_CLOSE`, `EUR_CLOSE` (made-up par closes) and `FX_SPOTS` (made-up
    spots) from the shared `market` module. The EUR/USD vol quotes below are
    made-up data for illustration, not a market record; so are the trade
    terms.

Run (from examples/python)
    python -m fx.fx_option
    cargo run -p helixio-examples --example fx-fx_option
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, FX_SPOTS, MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: the EUR/USD smile at
# one, three, six and twelve months, as (expiry, ATM vol, 25-delta risk
# reversal, 25-delta butterfly). The risk reversal is negative: euro puts are
# bid over euro calls, the usual skew when the market fears a weaker euro.
EURUSD_SMILE = [
    (dt.date(2026, 12, 2), 0.0705, -0.0045, 0.0016),
    (dt.date(2027, 2, 2), 0.0720, -0.0055, 0.0019),
    (dt.date(2027, 5, 3), 0.0745, -0.0065, 0.0022),
    (dt.date(2027, 11, 2), 0.0770, -0.0075, 0.0026),
]
# Made-up trade terms: a six-month 25-delta EUR call on 20 million euros,
# expiring Monday 3 May 2027 and delivering two business days later.
NOTIONAL = 20_000_000.0
EXPIRY, DELIVERY = dt.date(2027, 5, 3), dt.date(2027, 5, 5)
SPOT = next(rate for base, quote, rate in FX_SPOTS if (base, quote) == ("EUR", "USD"))

# --- 1. Mark the market and the smile ------------------------------------------
# The rates and the spot give the forward; the surface gives the vol. One
# surface per pair, under the delta convention its quotes were made in.
surface = hlx.vols.FxVolSurface("EUR", "USD", MARKET_DATE, EURUSD_SMILE)
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_recipe_quotes("EUR", EUR_CLOSE)
    .with_fx_rates(FX_SPOTS)
    .with_fx_vols(surface)
)


def option(kind, **strike):
    """A EUR `kind` on the notional for the six-month dates, struck by `strike`."""
    return hlx.products.fx_option(
        "EUR", "USD", base_amount=NOTIONAL, kind=kind, expiry=EXPIRY, value_date=DELIVERY, **strike
    )


def resolved(instrument):
    """What the option resolved to on the market: forward, strike, vol, signed
    delta and years to expiry."""
    d = instrument.diagnostics(market)
    return d.forward, d.strike, d.vol, d.delta, d.expiry_years


# --- 2. Read the smile ---------------------------------------------------------
# Each expiry's three quotes become three node vols: 25P = ATM + BF - RR/2,
# 25C = ATM + BF + RR/2. So the risk reversal is the call wing less the put
# wing, and the butterfly how far the wings' average sits above ATM. The vol
# term structure rises with expiry here, as it usually does in a calm market.
for expiry, atm, rr, bf in EURUSD_SMILE:
    put, at_the_money, call = (surface.vol_at_quote(expiry, q) for q in ("25P", "ATM", "25C"))
    print(f"{expiry}  25P {put:.4%}  ATM {at_the_money:.4%}  25C {call:.4%}")
    assert abs((call - put) - rr) < 1e-15 and abs((call + put) / 2.0 - at_the_money - bf) < 1e-15
assert surface.smile(EXPIRY).quotes() == ["25P", "ATM", "25C"]

# --- 3. Book the 25-delta call by its delta ------------------------------------
# `delta=0.25` asks for the strike where the call's spot delta is 0.25 at the
# vol the smile reads there: a fixed point the pricer solves, since the vol
# depends on the strike and the strike on the vol. On a smile that quotes the
# 25C node, that is the node itself. A 25-delta call is out of the money, so
# its strike sits above the forward.
call = option(hlx.products.OptionKind.Call, delta=0.25)
forward, strike, vol, delta, years = resolved(call)
npv = call.npv(market)
print(f"25-delta call: forward {forward:.6f}  strike {strike:.6f}  vol {vol:.4%}  delta {delta:.6f}")
print(f"premium {npv:,.2f} USD = {npv / NOTIONAL * 1e4:.2f} USD pips per euro")
assert abs(delta - 0.25) < 1e-9
assert abs(vol - surface.vol_at_quote(EXPIRY, "25C")) < 1e-12
assert strike > forward, "a 25-delta call is out of the money"

# --- 4. The same option at its strike ------------------------------------------
# Once dealt, a delta-quoted option is confirmed at an absolute strike. Booked
# at the strike the delta resolved to, it reads the same vol and is worth the
# same.
at_strike = option(hlx.products.OptionKind.Call, strike=strike)
print(f"booked at {strike:.6f}: {at_strike.npv(market):,.2f} USD")
assert abs(at_strike.npv(market) - npv) < 1e-6

# --- 5. Garman-Kohlhagen by hand -----------------------------------------------
# The premium is Black-76 on the forward to delivery, on the notional,
# discounted on the dollar curve to the delivery date (the day the premium's
# underlying exchange settles). The spot delta is the forward delta N(d1)
# scaled by the euro discount factor to delivery: what a spot hedge needs.
p_usd = market.discount_factor("USD", DELIVERY)
p_eur = market.discount_factor("EUR", DELIVERY)
by_hand = NOTIONAL * p_usd * hlx.models.black76(forward, strike, vol, years, hlx.products.OptionKind.Call)
spot_delta = hlx.vols.fx_delta(forward, strike, vol, years, p_eur, hlx.vols.DeltaConvention.Spot, hlx.products.OptionKind.Call)
print(f"by hand {by_hand:,.2f} USD; spot delta {spot_delta:.6f}")
assert abs(npv - by_hand) < 1e-6
assert abs(spot_delta - delta) < 1e-12

# --- 6. Put-call parity --------------------------------------------------------
# Long a call and short a put at one strike is a forward bought at that strike,
# whatever the vol: C - P = (F - K) x N x P_USD(delivery).
put = option(hlx.products.OptionKind.Put, strike=strike)
parity = (forward - strike) * NOTIONAL * p_usd
print(f"call - put {npv - put.npv(market):,.2f}  forward at the strike {parity:,.2f}")
assert abs((npv - put.npv(market)) - parity) < 1e-6

# --- 7. Delta and vega against bumps -------------------------------------------
# The report's FX delta is in euros per unit of EUR/USD: the option's delta on
# the notional, carried from today's rate to the quoted spot (whose date is
# two days later). Its vega is dollars per vol point. A bump re-reads the
# smile: the spot moves the forward, and the smile's node strikes move with it
# (they sit at deltas), so the bumped delta includes the smile's slope and
# differs by a little; a parallel vol bump moves every node alike and agrees
# closely.
book = hlx.Book().add("EURUSD-25C", at_strike, 1.0)
book.attach_market(market)
report = book.report([hlx.risk.NPV, hlx.risk.fx.FX_DELTA, hlx.risk.fx.FX_VEGA])
print(report)
rows = dict(zip(report.to_dict()["measure"], report.to_dict()["value"]))
today = market.fx_rate_today("EUR", "USD")
assert abs(rows["FX_DELTA"] - NOTIONAL * delta * today / SPOT) < 1e-6 * NOTIONAL
h = 1e-4
spot_bumped = (
    book.under(hlx.Scenario("up").shift("fx(EUR/USD)", h)).npv()
    - book.under(hlx.Scenario("down").shift("fx(EUR/USD)", -h)).npv()
) / (2.0 * h * SPOT)
vol_bumped = (
    book.under(hlx.Scenario("vol up").shift("fx_vol(EUR/USD)", 0.001, shift_type=hlx.risk.ShiftType.Absolute)).npv()
    - book.under(hlx.Scenario("vol down").shift("fx_vol(EUR/USD)", -0.001, shift_type=hlx.risk.ShiftType.Absolute)).npv()
) / 0.2
print(f"spot bump {spot_bumped:,.0f} against {rows['FX_DELTA']:,.0f}; vol bump {vol_bumped:,.2f} against {rows['FX_VEGA']:,.2f}")
assert abs(spot_bumped - rows["FX_DELTA"]) < 0.05 * rows["FX_DELTA"], "the smile's slope, a few percent"
assert abs(vol_bumped - rows["FX_VEGA"]) < 0.02 * rows["FX_VEGA"]

# --- 8. From expiry an option is the exercised forward -------------------------
# A call struck at 1.1200 expired at today's cut, in the money. It has been
# exercised: the holder now owns euros at 1.1200 for delivery on the spot date,
# which is a forward at the strike and is marked as one.
expired = hlx.products.fx_option(
    "EUR", "USD", base_amount=NOTIONAL, kind=hlx.products.OptionKind.Call, expiry=MARKET_DATE,
    value_date=dt.date(2026, 11, 4), strike=1.1200,
)
exercised = hlx.products.fx_forward(
    "EUR", "USD", base_amount=NOTIONAL, contract_rate=1.1200, value_date=dt.date(2026, 11, 4)
)
print(f"expired call {expired.npv(market):,.2f}; the forward at its strike {exercised.npv(market):,.2f}")
assert abs(expired.npv(market) - exercised.npv(market)) < 1e-6

# --- 9. Digital, geometric Asian and quanto payoffs ---
terms = dict(base_amount=NOTIONAL, expiry=EXPIRY, strike=1.16, kind=hlx.products.OptionKind.Call)
gbp = market.with_discount("GBP", hlx.curves.DiscountCurve.flat(MARKET_DATE, 0.03))
digital = hlx.products.fx_digital("EUR", "USD", **terms)
asian = hlx.products.fx_geometric_asian("EUR", "USD", **terms)
quanto = hlx.products.fx_quanto(
    "EUR", "USD", settlement="GBP", conversion=0.75, cross_vol=0.10, correlation=-0.25, **terms,
)
print(f"digital USD {digital.npv(market):.2f} Asian USD {asian.npv(market):.2f} quanto GBP {quanto.npv(gbp):.2f}")

# --- 10. Seasoned arithmetic Asian ---
report = hlx.models.fx_path_risk(
    "arithmetic", 1.1, 1.09, [0.25, 0.5, 0.75], 0.04, 0.02, 0.12,
    history=[1.08], paths=8192,
)
print(f"Asian price {report['estimate'][0]:.6f} standard error {report['stderr'][0]:.6f}")
