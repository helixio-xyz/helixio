"""An asset swap at the 2 November 2026 close: a fixed bond quoted as a floating spread.

What it is
    An investor buys a fixed-rate bond and, in the same package, enters a swap
    that pays away the bond's fixed coupons and receives a floating index plus
    a spread. The package turns a fixed bond into a floating-rate credit
    exposure, and the spread it earns (the asset-swap spread) is how credit
    desks compare bonds of different coupons and maturities on one scale.
    The cross-currency version swaps the same euro bond into dollar floating
    flows, for a dollar investor who wants the euro issuer's credit without
    the currency or rate risk.

Convention
    Par-par: the investor pays par (100) for the package whatever the bond's
    dirty price, and the swap absorbs the difference up front; the floating
    leg runs on the face. Proceeds: the floating leg runs on the cash actually
    paid, the dirty price. The floating leg here is three-month EURIBOR, ACT/360,
    reset quarterly and rolled back from the bond's maturity; the package
    settles T+2, on 4 November, so no reset has fixed yet. The cross-currency
    package converts the face at a contract EUR/USD rate and pays dollar SOFR,
    compounded quarterly.

What it shows
    1. the bond and the package around it;
    2. the par asset-swap spread, at which the package is worth nothing;
    3. the value is a straight line in the spread, with the annuity as slope;
    4. par-par against proceeds: the price ratio links their spreads;
    5. a EURIBOR basis over €STR lands in the spread;
    6. the same bond swapped into dollars, par spread and FX exposure.

Market
    `EUR_CLOSE`, `USD_SOFR_CLOSE` and `FX_SPOTS` (made-up closes),
    `EUR_ESTR_PRINTS` and `USD_SOFR_PRINTS` (synthetic) from the shared `market`
    module. The bond, its price and the traded spread are made-up data for
    illustration, not a market record: a fictional corporate, Examplia
    Industrie SA. With no cross-currency basis quoted in the shared market,
    euro cash under a dollar CSA is discounted on the €STR curve itself, a
    simplification a real desk would replace with a basis-implied curve.

Run (from examples/python)
    python -m bonds.asset_swap
    cargo run -p helixio-examples --example bonds-asset_swap
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, EUR_ESTR_PRINTS, FX_SPOTS, MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

# Made-up data for illustration, not a market record: Examplia Industrie SA
# 3.25% annual notes of 15 June 2031, ten million face, bought at 101.20 dirty
# for settlement on 4 November 2026; the desk's traded spread is 50bp.
FACE = 10_000_000.0
COUPON = 0.0325
ISSUE, MATURITY = dt.date(2025, 6, 15), dt.date(2031, 6, 15)
START = dt.date(2026, 11, 4)
PRICE = 101.20
TRADED = 0.0050
EURIBOR = "EUR-EURIBOR-3M"

# --- 1. The bond and the package around it -------------------------------------
# The bond on its own is a plain bullet; the package is booked on the callable
# form with no calls, which is how every bond enters a structure. The first
# market is one curve: €STR discounts and also projects EURIBOR, so there is no
# basis yet and the spread is pure bond-versus-curve. On that market the "fair"
# dirty price is what the bond's flows are worth, carried to settlement.
bond = hlx.products.fixed_rate_bond(
    "EUR", ISSUE, MATURITY, coupon=COUPON, frequency=hlx.dates.Frequency.Annual, day_count=hlx.dates.DayCountFraction.ActActIcma, face=FACE
)
bullet = hlx.products.callable_bond(bond, [])


def package(price, spread, kind=hlx.products.AssetSwapKind.ParPar, position=hlx.products.Position.Long):
    """The bond bought at `price` dirty, swapped into EURIBOR plus `spread`."""
    return hlx.products.asset_swap(
        bullet, START, EURIBOR, hlx.dates.Frequency.Quarterly, notional=FACE, dirty_price=price, spread=spread, kind=kind, position=position
    )


estr_only = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(EUR_ESTR_PRINTS)
    .with_recipe_quotes("EUR", {"EUR-ESTR-OIS": EUR_CLOSE["EUR-ESTR-OIS"]})
)
estr = estr_only.curve("discount(EUR)")
one_curve = estr_only.with_projection(EURIBOR, estr)
fair = bullet.npv(one_curve) / estr.discount(START) / FACE * 100.0
print(f"bond worth on €STR   {bullet.npv(one_curve):,.2f}")
print(f"fair dirty price     {fair:.6f}   paid {PRICE:.2f}")
assert fair > PRICE, "bought below its curve value: the spread will be positive"

# --- 2. The par asset-swap spread ---------------------------------------------
# The par spread is the spread over EURIBOR at which the package, bought at
# 101.20, is worth nothing to the buyer. It is the bond's credit spread as the
# swap market sees it: what the investor earns over the floating index for
# taking the issuer's risk. Struck there, the package is worth zero.
par = package(PRICE, 0.0).par_spread(one_curve)
print(f"par asset-swap spread  {par * 10_000:.4f} bp")
assert par > 0.0
assert abs(package(PRICE, par).npv(one_curve)) < 1e-6, "struck at par, worth nothing"

# --- 3. The value is a straight line in the spread ----------------------------
# Every basis point of spread is paid on every floating period, so the
# package's value moves by the floating leg's annuity (notional x accrual x
# discount factor, summed) per unit of spread, and not at all otherwise: the
# second difference is zero. A package traded at 50bp is therefore worth
# (traded - par) x annuity, and the seller holds exactly the opposite.
at = {s: package(PRICE, s).npv(one_curve) for s in (0.0, 0.01, 0.02)}
annuity = (at[0.02] - at[0.0]) / 0.02
marked = package(PRICE, TRADED).npv(one_curve)
sold = package(PRICE, TRADED, position=hlx.products.Position.Short).npv(one_curve)
print(f"annuity              {annuity:,.2f}  (currency-years)")
print(f"traded at {TRADED * 10_000:.0f}bp, buyer  {marked:,.2f}")
print(f"traded at {TRADED * 10_000:.0f}bp, seller {sold:,.2f}")
assert abs(at[0.0] - 2.0 * at[0.01] + at[0.02]) < 1e-6, "linear in the spread"
assert abs(marked - (TRADED - par) * annuity) < 1e-6
assert sold == -marked, "payer = -receiver"

# --- 4. Par-par against proceeds -----------------------------------------------
# Bought at exactly its fair price, either kind leaves only the floating leg's
# small residual (a projection-versus-discount timing effect), and the two
# agree. Away from fair, a proceeds package runs the floating leg on the cash
# paid, 101.20% of face, so the same up-front premium is spread over a bigger
# notional: the spread above the residual shrinks by the price ratio.
residual = package(fair, 0.0).par_spread(one_curve)
residual_proceeds = package(fair, 0.0, hlx.products.AssetSwapKind.Proceeds).par_spread(one_curve)
proceeds = package(PRICE, 0.0, hlx.products.AssetSwapKind.Proceeds).par_spread(one_curve)
print(f"residual, each kind  {residual * 10_000:.6f} bp  {residual_proceeds * 10_000:.6f} bp")
print(f"par-par spread       {par * 10_000:.4f} bp")
print(f"proceeds spread      {proceeds * 10_000:.4f} bp")
assert abs(residual) < 1e-5 and abs(residual - residual_proceeds) < 1e-12
assert abs((proceeds - residual) - (par - residual) / (PRICE / 100.0)) < 1e-12
assert proceeds < par, "a premium bond's proceeds spread is the tighter"

# --- 5. A EURIBOR basis lands in the spread ------------------------------------
# On the full EUR close EURIBOR is projected off its own curve, above €STR.
# The discount curve is the same, but the floating leg the buyer receives now
# pays more, so less spread is needed on top: the par spread falls by the
# basis, and the slope is still the annuity.
on_basis = hlx.MarketContext(MARKET_DATE).with_fixings(EUR_ESTR_PRINTS).with_recipe_quotes("EUR", EUR_CLOSE)
par_on_basis = package(PRICE, 0.0).par_spread(on_basis)
slope = (package(PRICE, 0.02).npv(on_basis) - package(PRICE, 0.0).npv(on_basis)) / 0.02
print(f"par spread, one curve  {par * 10_000:.4f} bp")
print(f"par spread, on a basis {par_on_basis * 10_000:.4f} bp")
print(f"basis taken out        {(par - par_on_basis) * 10_000:.4f} bp")
assert on_basis.curve("discount(EUR)").discount(MATURITY) == estr.discount(MATURITY)
assert par_on_basis < par
assert abs(slope - annuity) < 1e-6, "the basis moves the level, not the annuity"
assert abs(package(PRICE, par_on_basis).npv(on_basis)) < 1e-6

# --- 6. The same bond swapped into dollars ------------------------------------
# A dollar investor buys the euro bond and swaps it into SOFR: the package
# converts the face at a contract EUR/USD rate (here the close's spot) and the
# floating leg pays compounded SOFR plus a spread in dollars. The bond's euro
# flows are valued on their own curve under the dollar CSA and converted at
# spot, so the package is struck at a par spread that zeroes it, the seller
# holds the opposite, and the buyer stays short the bond's euro value in FX: a
# cent up in spot costs about a cent of the bond's euro value.
eur_usd = next(rate for base, quote, rate in FX_SPOTS if (base, quote) == ("EUR", "USD"))
marked_usd = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(EUR_ESTR_PRINTS + USD_SOFR_PRINTS)
    .with_recipe_quotes("EUR", EUR_CLOSE)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
)


def dollars(spot):
    """Both markets, euro cash under a dollar CSA on €STR, EUR/USD at `spot`."""
    eur = marked_usd.curve("discount(EUR)")
    return marked_usd.with_discount("EUR", eur, collateral="USD").with_fx_rates([("EUR", "USD", spot)])


def cross(spread, position=hlx.products.Position.Long):
    """The bond swapped into SOFR plus `spread`, par-par at the contract rate."""
    return hlx.products.asset_swap(
        bullet, START, "USD-SOFR", hlx.dates.Frequency.Quarterly, notional=FACE, dirty_price=PRICE, spread=spread, position=position, fx_rate=eur_usd
    )


usd = dollars(eur_usd)
par_usd = cross(0.0).par_spread(usd)
move = cross(0.0).npv(dollars(eur_usd + 0.01)) - cross(0.0).npv(usd)
bond_eur = bullet.npv(marked_usd)
print(f"SOFR par spread      {par_usd * 10_000:.4f} bp")
print(f"traded 50bp, buyer   {cross(TRADED).npv(usd):,.2f} USD")
print(f"spot +1 cent         {move:,.2f} USD against -0.01 x {bond_eur:,.2f}")
assert abs(cross(par_usd).npv(usd)) < 1e-6, "struck at par, worth nothing"
assert cross(TRADED, position=hlx.products.Position.Short).npv(usd) == -cross(TRADED).npv(usd)
assert abs(move + 0.01 * bond_eur) < 1e-3 * abs(0.01 * bond_eur), "short the bond's euro value in FX"
