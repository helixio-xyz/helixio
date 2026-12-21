"""A bond by identifier: the market fetches what it lacks and reads the bond.

What it is
    A risk desk with two corporate identifiers and a dated market, wanting
    each bond's price, yield, z-spread and DV01 at the 2 November 2026 close.
    `MarketContext.bond(id)` resolves the identifier through the market's data
    source: the bond's reference data first, then its price at the market's
    date. The market already holds the swap curve, so only the price is
    fetched. Every reading is a method with no argument.

Convention
    The price is the clean quote, per 100 of face, at the bond's settlement
    date. The yield is on the security's own convention; the z-spread is the
    continuously compounded spread over the discount curve of the bond's
    currency that reprices the quote; DV01 is per 100 of face at the yield.
    The I-spread is the yield over the par SOFR swap rate from the swap's
    spot date to the bond's maturity, restated on the yield's semi-annual
    compounding; the asset-swap spread is the par-par
    spread over SOFR. A bond whose specification states a call at par is
    still the bullet to maturity for its price, yield, spreads and DV01; the
    call is read only by the yield to call and the yield to worst. A bank
    bond that switches to floating is read to its switch, callable at par:
    every reading, its yield included, is the fixed bullet's to that date.

What it shows
    1. the swap curve from the close, on a market with a data source;
    2. a bond resolved by its ticker: static, then price, from the source;
    3. its readings and its spreads to swaps, and that the market asked of
       is unchanged;
    4. a bond with a par call three months before maturity: its call yields;
       and a bank bond read to its switch to floating;
    5. both bonds as one table;
    6. a what-if price.

Market
    `USD_SOFR_CLOSE` (made-up SOFR OIS par closes) from the shared `market`
    module. The source, the bonds, their identifiers and their prices are
    made-up data for illustration, not a market record: two fictional
    issuers.

Run (from examples/python)
    python -m bonds.bond_handle
    cargo run -p helixio-examples --example bonds-bond_handle
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record.
BULLET = "US0000HARB32"
BULLET_TICKER = "HARBORLINE 4.85 03/01/32"
CALLED = "US0000KESL35"
PAR_CALL = dt.date(2035, 6, 1)
BANK = "US0000GRBK31"
SWITCH = dt.date(2030, 11, 1)

SPECS = [
    hlx.bonds.BondSpec(
        BULLET, "USD", "2026-03-01", "2032-03-01",
        coupon=0.0485, frequency=hlx.dates.Frequency.SemiAnnual, day_count=hlx.dates.DayCountFraction.ActActIcma, aliases=[BULLET_TICKER],
    ),
    hlx.bonds.BondSpec(
        CALLED, "USD", "2025-09-01", "2035-09-01",
        coupon=0.0525, frequency=hlx.dates.Frequency.SemiAnnual, day_count=hlx.dates.DayCountFraction.Thirty360, calls=[(PAR_CALL, 100.0)],
    ),
    # A 6NC5: fixed to its switch a year before maturity, then SOFR + 1.28%.
    hlx.bonds.BondSpec(
        BANK, "USD", "2025-11-01", "2031-11-01",
        coupon=0.0500, frequency=hlx.dates.Frequency.SemiAnnual, day_count=hlx.dates.DayCountFraction.Thirty360,
        switch={"date": SWITCH, "index": "USD-SOFR", "margin": 0.0128},
    ),
]
PRICES = {BULLET: 99.60, CALLED: 101.25, BANK: 100.75}


class Desk:
    """A made-up desk serving the bonds' reference data and clean prices: a
    plain class, no helixio base. It keeps count of what it was asked."""

    def __init__(self):
        self.asked = []

    def securities(self, ask):
        self.asked.append(("securities", list(ask.ids)))
        return {i: s for i in ask.ids for s in SPECS if i == s.identifier or i in s.aliases}

    def fetch(self, demand, as_of):
        self.asked.append(("fetch", list(demand.bond_quotes)))
        return hlx.MarketData(
            bond_quotes=[(i, as_of, PRICES[i], "clean") for i in demand.bond_quotes],
        )


# --- 1. The swap curve from the close, on a market with a data source --------
desk = Desk()
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_data_source(desk)
)
assert market.has(hlx.MarketKind.Discount, "USD")

# --- 2. A bond resolved by its ticker ----------------------------------------
# The market lacks the bond: its reference data is asked of the source by the
# ticker given, then its price at the market's date. The curve is held, so it
# is not fetched.
bond = market.bond(BULLET_TICKER)
print(f"resolved             {BULLET_TICKER} -> {bond.identifier}")
print(f"source asked         {desk.asked}")
assert bond.identifier == BULLET
assert desk.asked == [("securities", [BULLET_TICKER]), ("fetch", [BULLET])]

# --- 3. Its readings ---------------------------------------------------------
# Each reading is the function it wraps at the bond's price and settlement.
# The handle holds the market it built; the market asked of is unchanged.
print(f"clean / dirty        {bond.clean:.4f} / {bond.dirty:.4f}")
print(f"yield                {bond.quoted_yield() * 100:.4f}%")
print(f"z-spread             {bond.z_spread() * 10_000:.2f} bp")
print(f"DV01 per 100         {bond.dv01():.5f}")
print(f"modified duration    {bond.modified_duration():.4f}")
# Spreads to swaps: the yield over the par SOFR swap rate to maturity, and the
# par-par asset-swap spread over SOFR. Both against USD's reference swap, SOFR
# OIS, with no argument.
print(f"I-spread             {bond.i_spread() * 10_000:.2f} bp")
print(f"asset-swap spread    {bond.asset_swap_spread() * 10_000:.2f} bp")
# The swap rate does not depend on the bond's price, so at another price the
# I-spread moves by exactly the yield's move.
moved = bond.with_price(99.0)
assert abs((moved.i_spread() - bond.i_spread()) - (moved.quoted_yield() - bond.quoted_yield())) < 1e-12
assert abs(bond.clean - PRICES[BULLET]) < 1e-7
assert abs(bond.bond.price(bond.quoted_yield(), bond.settlement) - bond.clean) < 1e-7
assert bond.call_date is None
assert not market.has(hlx.MarketKind.Security, BULLET)

# --- 4. A bond with a par call -----------------------------------------------
# Trading above par, it is worst to its call: the issuer would redeem at 100
# three months early. Its price and z-spread are the bullet's; its yield, as
# the street quotes it, is the yield to worst.
called = market.bond(CALLED)
worst_date, worst = called.yield_to_worst()
print(f"par call             {called.call_date}")
print(f"yield to call        {called.yield_to_call() * 100:.4f}%")
print(f"yield to worst       {worst * 100:.4f}% on {worst_date}")
assert called.call_date == PAR_CALL
assert called.yield_to_call() < called.yield_to_maturity()
assert (worst_date, worst) == (PAR_CALL, called.yield_to_call())
assert called.quoted_yield() == worst

# A bank bond switching to floating is quoted to its switch: the bond is the
# fixed bullet to that date, so its yield is the yield to the switch.
bank = market.bond(BANK)
print(f"switch to floating   {bank.call_date}, maturity {bank.spec.maturity}")
print(f"yield to switch      {bank.quoted_yield() * 100:.4f}%")
assert bank.call_date == SWITCH and bank.bond.maturity() == SWITCH
assert bank.quoted_yield() == bank.yield_to_call()
assert bank.yield_to_worst() == (SWITCH, bank.quoted_yield())

# --- 5. Both bonds as one table ----------------------------------------------
both = market.bonds([BULLET, CALLED])
table = hlx.bonds.readings(both)
print(table)
assert table.to_dict()["id"] == [BULLET, CALLED]
assert table.to_dict()["call_date"] == [None, PAR_CALL]

# --- 6. A what-if price ------------------------------------------------------
# The same bond at another price: a new handle, the original unchanged.
cheaper = bond.with_price(98.60)
print(f"at 98.60             yield {cheaper.quoted_yield() * 100:.4f}%, "
      f"z-spread {cheaper.z_spread() * 10_000:.2f} bp")
assert cheaper.quoted_yield() > bond.quoted_yield() and cheaper.z_spread() > bond.z_spread()
assert abs(bond.clean - PRICES[BULLET]) < 1e-7
