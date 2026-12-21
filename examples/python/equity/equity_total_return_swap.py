"""Equity total return swaps, on one name and on a basket, at the 2 November 2026 close.

What it is
    A total return swap passes the whole economic return of shares (price
    moves plus dividends) from one party to the other, against a funding leg:
    interest on the money the shares cost. The total-return receiver is long
    the shares without owning them, financed by the dealer; the dealer, who
    holds the shares as the hedge, earns the funding. It is how hedge funds
    run leveraged equity books and how a holder lends out balance sheet.

Convention
    The swap resets periodically: at each reset the price return over the
    period and the dividends gone ex in it are settled, and the notional
    resets to the new price. The funding leg pays a fixed rate, or an
    overnight index (here SOFR) plus a margin, accrued Act/360 on the notional
    at the period's start price. Between resets the swap is worth the period
    under way: the shares at spot against the period's start price, plus the
    dividends gone ex in the period, less the funding accrued. Dividends are
    read as `DIV-<name>` fixings on their ex-dates.

What it shows
    1. one statement to a market: the USD close, the SOFR prints and two
       share spots;
    2. the receiver on fixed funding: the period's price return less the
       funding accrued, by formula;
    3. the payer is the receiver with the sign turned;
    4. a dividend gone ex in the period adds to the return; one before the
       period does not;
    5. it is delta one: a dollar on the share is the quantity in dollars;
    6. SOFR funding: a margin move costs the margin on the notional for the
       days accrued, and with no funding the swap is the price return alone;
    7. a basket: each name returns on its own spot, funding on the sum.

Market
    `USD_SOFR_CLOSE` (made-up par closes) and `USD_SOFR_PRINTS` (synthetic)
    from the shared `market` module. The shares NWND and
    HLCN (fictional companies), their spots and dividends below are made-up
    data for illustration, not a market record; so are the trade terms.

Run (from examples/python)
    python -m equity.equity_total_return_swap
    cargo run -p helixio-examples --example equity-equity_total_return_swap
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

# Made-up data for illustration, not a market record: the two spots at the
# close, and NWND's dividends: 0.55 a share gone ex on 28 October (in the
# current period) and 0.50 on 7 August (before it).
SPOTS = {"NWND": 84.50, "HLCN": 212.00}
DIV_IN_PERIOD = ("DIV-NWND", dt.date(2026, 10, 28), 0.55)
DIV_BEFORE = ("DIV-NWND", dt.date(2026, 8, 7), 0.50)
# Made-up trade terms: 20,000 NWND from 81.20, quarterly resets from Monday
# 19 October 2026, funded at 4.10% fixed.
QUANTITY, INITIAL = 20_000.0, 81.20
RESETS = [dt.date(2026, 10, 19), dt.date(2027, 1, 19), dt.date(2027, 4, 19), dt.date(2027, 7, 19)]
FUNDING = 0.0410
ELAPSED = (MARKET_DATE - RESETS[0]).days / 360.0  # Act/360, start of period to the close


def marked(nwnd=SPOTS["NWND"]):
    """The USD close and SOFR prints with the two spots (NWND at `nwnd`)."""
    return (
        hlx.MarketContext(MARKET_DATE)
        .with_recipe_quotes("USD", USD_SOFR_CLOSE)
        .with_fixings(USD_SOFR_PRINTS)
        .with_equity_spot("NWND", nwnd)
        .with_equity_spot("HLCN", SPOTS["HLCN"])
    )


def swap(**funding):
    """The total return on the NWND position, receiving it unless told otherwise."""
    return hlx.products.equity_total_return_swap(
        "NWND", "USD", quantity=QUANTITY, initial_price=INITIAL, reset_schedule=RESETS, **funding
    )


# --- 1. Mark the market --------------------------------------------------------
# The swap reads the share's spot and, for floating funding, the SOFR prints
# accrued so far in the period: what has accrued is known, so no forecast
# enters. Spots are pinned under the share's name.
market = marked()
print("market holds:", market.contents())

# --- 2. The receiver on fixed funding ------------------------------------------
# The period began on 19 October at 81.20 a share. Since then NWND has risen to
# 84.50, and the receiver has owed 4.10% Act/360 on 20,000 x 81.20 for the 14
# days accrued. The value is the gain less that funding, undiscounted: both
# are settled amounts accrued to date.
receiver = swap(funding_rate=FUNDING).npv(market)
by_formula = QUANTITY * (SPOTS["NWND"] - INITIAL) - QUANTITY * INITIAL * FUNDING * ELAPSED
print(f"receiver {receiver:,.2f} USD (by formula {by_formula:,.2f})")
assert abs(receiver - by_formula) < 1e-9

# --- 3. The payer --------------------------------------------------------------
# The dealer's side: paying the total return, receiving the funding.
payer = swap(funding_rate=FUNDING, side="payer").npv(market)
print(f"payer {payer:,.2f} USD")
assert payer == -receiver

# --- 4. Dividends --------------------------------------------------------------
# A dividend gone ex in the period belongs to the total return: the receiver
# is owed 0.55 on each of its 20,000 shares. A dividend gone ex before the
# period began was settled at an earlier reset, so it adds nothing now.
with_div = swap(funding_rate=FUNDING).npv(market.with_fixings([DIV_IN_PERIOD]))
before = swap(funding_rate=FUNDING).npv(market.with_fixings([DIV_BEFORE]))
print(f"with the 28 October dividend {with_div:,.2f}; with the 7 August one {before:,.2f}")
assert abs(with_div - (receiver + QUANTITY * DIV_IN_PERIOD[2])) < 1e-9
assert before == receiver

# --- 5. Delta one --------------------------------------------------------------
# A total return swap is the shares, synthetically: a dollar on NWND is
# 20,000 dollars on the swap, exactly, with no convexity.
up = swap(funding_rate=FUNDING).npv(marked(SPOTS["NWND"] + 1.0))
print(f"NWND +1.00: {up - receiver:,.2f} USD")
assert abs((up - receiver) - QUANTITY) < 1e-6

# --- 6. SOFR funding -----------------------------------------------------------
# Most TRS fund on an overnight index plus a margin: here SOFR + 60bp,
# compounded over the period from the published prints. Whatever SOFR did, a
# tenth of a point more margin costs 0.10% Act/360 on the notional for the
# days accrued. And with neither index nor margin (gearing nought), the swap
# is the price return alone.
sofr = swap(funding_index="USD-SOFR", funding_margin=0.0060).npv(market)
wider = swap(funding_index="USD-SOFR", funding_margin=0.0070).npv(market)
unfunded = swap(funding_rate=0.0).npv(market)
print(f"SOFR + 60bp {sofr:,.2f}; + 70bp {wider:,.2f}; unfunded {unfunded:,.2f}")
assert abs((sofr - wider) - QUANTITY * INITIAL * 0.0010 * ELAPSED) < 1e-6
assert abs(unfunded - QUANTITY * (SPOTS["NWND"] - INITIAL)) < 1e-9
assert unfunded > sofr > wider, "funding is a cost to the receiver"

# --- 7. A basket ---------------------------------------------------------------
# One swap on 20,000 NWND from 81.20 and 4,000 HLCN from 218.40: each name
# returns on its own spot, and the funding accrues on the sum of quantity
# times start price, the cash the dealer laid out for the hedge.
basket = hlx.products.equity_basket_total_return_swap(
    [{"equity": "NWND", "quantity": QUANTITY, "initial_price": INITIAL}, {"equity": "HLCN", "quantity": 4_000.0, "initial_price": 218.40}], "USD", reset_schedule=RESETS, funding_rate=FUNDING
)
gains = QUANTITY * (SPOTS["NWND"] - INITIAL) + 4_000.0 * (SPOTS["HLCN"] - 218.40)
funding = (QUANTITY * INITIAL + 4_000.0 * 218.40) * FUNDING * ELAPSED
print(f"basket {basket.npv(market):,.2f} USD (by formula {gains - funding:,.2f})")
assert abs(basket.npv(market) - (gains - funding)) < 1e-9
