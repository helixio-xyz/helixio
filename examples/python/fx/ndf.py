"""A USD/INR non-deliverable forward at the 2 November 2026 close.

What it is
    An NDF is an FX forward that never exchanges the restricted currency.
    The Indian rupee cannot be freely delivered offshore, so an offshore
    investor hedging rupee bonds, or an importer outside India, trades the
    rupee against dollars for cash: on the fixing date the published USD/INR
    reference rate is compared with the contract rate, and the difference on
    the notional is paid in dollars two business days later.

Convention
    The terms come from the market's EMTA template (here `INR-USD-NDF`): spot
    two business days after trade on the joint Mumbai and New York calendar,
    the value date the tenor from spot, the fixing two Mumbai business days
    before value, on the RBI reference rate (key `FX-USDINR`). A buyer of the
    NDF buys dollars: at the fixing they receive N x (1 - K / fixing) dollars,
    positive when the rupee has weakened past the contract rate. Because no
    rupee changes hands, the rupee side discounts on the offshore curve:
    rupees under dollar collateral, marked from the NDF outrights themselves,
    not the onshore MIBOR swap curve. The two disagree, because capital
    controls keep onshore and offshore apart.

What it shows
    1. the NDF market: dollars, rupees onshore, rupees offshore from the
       outrights, and the spot;
    2. a three-month NDF drafted from its template: spot, fixing and value
       dates, the fixing two business days before value;
    3. its value is the offshore forward's difference from the contract rate,
       paid in dollars; the onshore forward is a different number it never
       reads;
    4. struck at the quoted outright it is worth nothing, and the short is
       the long with the sign turned;
    5. a seasoned NDF whose fixing has printed is a fixed dollar amount: it
       refuses to value without the print and, with it, no longer moves with
       the spot.

Market
    `USD_SOFR_CLOSE` (made-up par closes) from the shared `market` module.
    The rupee curves, outrights, spot and the RBI print below are made-up
    data for illustration, not a market record; so are the trade terms.

Run (from examples/python)
    python -m fx.ndf
    cargo run -p helixio-examples --example fx-ndf
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: USD/INR spot (rupees per
# dollar), the onshore MIBOR OIS curve, the offshore NDF outrights by tenor,
# and the RBI reference rate published on Friday 30 October.
USD_INR_SPOT = 88.40
INR_ONSHORE = {"INR-MIBOR-OIS": {"1Y": 0.0565, "2Y": 0.0572, "5Y": 0.0590}}
INR_OFFSHORE = {"INR-USD-NDF": {"1M": 88.58, "3M": 88.93, "6M": 89.46, "1Y": 90.52, "2Y": 92.60}}
RBI_PRINT = ("FX-USDINR", dt.date(2026, 10, 30), 88.31)

# Made-up trade terms: buy 5 million dollars against rupees three months out
# at 88.70. Three months from the 4 November spot is Thursday 4 February 2027.
NOTIONAL = 5_000_000.0
CONTRACT_RATE = 88.70
VALUE_DATE = dt.date(2027, 2, 4)

# --- 1. The NDF market ---------------------------------------------------------
# Dollars from the SOFR close. Rupees twice: onshore, from MIBOR swaps, which
# is the curve a bank in Mumbai funds on; and offshore, under dollar
# collateral (`INR-CSA-USD`), from the NDF outrights, which is the curve an
# offshore dealer's rupee forwards imply. The spot is rupees per dollar.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_recipe_quotes("INR", INR_ONSHORE)
    .with_fx_rates([("USD", "INR", USD_INR_SPOT)])
    .with_recipe_quotes("INR-CSA-USD", INR_OFFSHORE)
)
print("market holds:", [key for role, key in market.contents() if role in ("discount", "fx")])

# --- 2. Draft from the template ------------------------------------------------
# The template carries the EMTA terms, so the desk names only the trade date,
# tenor, notional and rate. Spot is Wednesday 4 November; three months on is
# the value date, and the fixing falls two business days before it. The
# fixing is the one market input the trade will ever need from the past.
template = hlx.templates.get("INR-USD-NDF")
ndf = template.ndf(MARKET_DATE, "3M", notional=NOTIONAL, forward_rate=CONTRACT_RATE)
value_date = VALUE_DATE
[(fixing_key, fixing_date)] = ndf.fixings_needed(value_date)
print(f"spot {template.spot_date(MARKET_DATE)}  fixes {fixing_key} on {fixing_date}  pays {value_date}")
assert fixing_key == "FX-USDINR"
assert template.spot_date(MARKET_DATE) < fixing_date < value_date
assert (value_date - fixing_date).days <= 4, "two business days, a weekend at most between"

# --- 3. The offshore forward prices it -----------------------------------------
# Today's rate is the spot carried back from its spot date; the offshore
# forward carries it to the value date through the dollar curve and the
# offshore rupee curve. The NDF pays N x (1 - K / F) dollars on the value
# date, discounted on the dollar curve. The onshore forward, through the MIBOR
# curve, is a different number: the onshore-offshore basis.
p_usd = market.discount_factor("USD", value_date)
offshore = (
    market.fx_rate_today("USD", "INR", collateral="USD")
    * p_usd
    / market.discount_factor("INR", value_date, collateral="USD")
)
onshore = market.fx_rate_today("USD", "INR") * p_usd / market.discount_factor("INR", value_date)
npv = ndf.npv(market)
by_formula = NOTIONAL * (1.0 - CONTRACT_RATE / offshore) * p_usd
print(f"offshore {offshore:.4f}  onshore {onshore:.4f}  basis {onshore - offshore:+.4f}")
print(f"long USD 5m at {CONTRACT_RATE}: {npv:,.2f} USD (by formula {by_formula:,.2f})")
assert abs(npv - by_formula) < 1e-6
assert abs(offshore - onshore) > 0.01, "the onshore forward is another market"
assert (npv > 0.0) == (offshore > CONTRACT_RATE), "the dollar buyer gains when the rupee weakens"

# --- 4. At the quoted outright -------------------------------------------------
# The offshore curve was marked from the outrights, so the offshore forward to
# the three-month value date is the 3M outright on the sheet, and an NDF
# struck there is worth nothing. The seller of the same NDF, short dollars,
# holds the buyer's value with the sign turned.
quoted = INR_OFFSHORE["INR-USD-NDF"]["3M"]
at_outright = template.ndf(MARKET_DATE, "3M", notional=NOTIONAL, forward_rate=quoted)
short = template.ndf(MARKET_DATE, "3M", notional=NOTIONAL, forward_rate=CONTRACT_RATE, position=hlx.products.Position.Short)
print(f"at the {quoted} outright {at_outright.npv(market):.6f}; the short {short.npv(market):,.2f}")
assert abs(offshore - quoted) < 1e-6
assert abs(at_outright.npv(market)) < 1e-3
assert abs(short.npv(market) + npv) < 1e-9 * NOTIONAL

# --- 5. A seasoned NDF after its fixing ----------------------------------------
# A one-month NDF struck at 87.95 fixed on Friday 30 October and pays on
# Tuesday 3 November. Valued without the RBI print it is refused: the trade's
# whole value is that number. With the print, the payoff is pinned at
# N x (1 - K / fixing), and the only thing left to mark is a day of dollar
# discounting: a move in the spot no longer changes it.
seasoned = hlx.products.fx_forward(
    "USD",
    "INR",
    base_amount=NOTIONAL,
    contract_rate=87.95,
    value_date=dt.date(2026, 11, 3),
    settlement_index="FX-USDINR",
    fixing_date=RBI_PRINT[1],
    settlement_currency="USD",
)
try:
    seasoned.npv(market)
except hlx.MissingMarketInputError as refused:
    print("without the print:", refused)
else:
    raise AssertionError("an NDF past its fixing must refuse to value without the print")
fixed = market.with_fixings([RBI_PRINT])
pinned = seasoned.npv(fixed)
by_hand = NOTIONAL * (1.0 - 87.95 / RBI_PRINT[2]) * market.discount_factor("USD", dt.date(2026, 11, 3))
book = hlx.Book().add("SEASONED", seasoned, 1.0)
book.attach_market(fixed)
moved = book.under(hlx.Scenario("USD/INR +2%").shift("fx(USD/INR)", 0.02)).npv()
print(f"fixed at {RBI_PRINT[2]}: {pinned:,.2f} USD (by hand {by_hand:,.2f}); spot +2%: {moved:,.2f}")
assert abs(pinned - by_hand) < 1e-6
assert moved == book.npv(), "a fixed NDF has no spot risk left"
