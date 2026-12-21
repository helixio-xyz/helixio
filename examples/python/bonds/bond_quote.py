"""A bond's closing quote held on the market: the price is the input, the spread is derived.

What it is
    A desk marking a corporate bond at the 2 November 2026 close. The market
    holds the bond's reference data under its identifier and the clean price
    it closed at; the security spread a valuation reads is not typed in, it is
    solved from that price. A bond that names its identifier as its spread
    key then values to the quote, and keeps doing so when the curve moves.

Convention
    A quote is tagged with what it measures: a clean or a dirty price per 100
    of face, a yield, or a spread. A price is taken at the bond's settlement
    date, which here is the close itself, so the cash per 100 is the clean
    price plus the coupon accrued to the close. The spread is the z-spread:
    one continuously compounded spread over the swap curve at which the
    discounted flows equal that cash. It is pinned flat under the security's
    canonical identifier, whichever of its identifiers the quote came under.

What it shows
    1. the swap curve from the close;
    2. the bond's reference data, held by identifier;
    3. the clean quote as a market input, and the spread it derives;
    4. the bond values to its quote;
    5. a quote that arrives under an alias lands on the same security;
    6. a spread key that is not the identifier gets no quote.

Market
    `USD_SOFR_CLOSE` (made-up SOFR OIS par closes) from the shared `market`
    module. The bond, its identifiers and its quote are made-up data for
    illustration, not a market record: a fictional logistics issuer.

Run (from examples/python)
    python -m bonds.bond_quote
    cargo run -p helixio-examples --example bonds-bond_quote
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: a 4.85% semiannual
# bond of a fictional issuer, "Harborline Logistics", maturing 1 March 2032,
# under a made-up identifier and a made-up ticker, closing at 99.60 clean.
ISIN = "US0000HARB32"
TICKER = "HARBORLINE 4.85 03/01/32"
ISSUE = dt.date(2026, 3, 1)
MATURITY = dt.date(2032, 3, 1)
COUPON = 0.0485
QUOTE = 99.60

SPEC = hlx.bonds.BondSpec(
    ISIN, "USD", ISSUE, MATURITY,
    coupon=COUPON, frequency=hlx.dates.Frequency.SemiAnnual, day_count=hlx.dates.DayCountFraction.ActActIcma, aliases=[TICKER],
)

# --- 1. The swap curve from the close ----------------------------------------
# The curve the spread is measured over: the SOFR OIS curve the USD recipe
# marks from the close. A price cannot be turned into a spread without it, so
# it is on the market before the quote is.
curves = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_CLOSE)
assert curves.has(hlx.MarketKind.Discount, "USD")

# --- 2. The bond's reference data, held by identifier ------------------------
# The market holds the bond's terms under its identifier, with its ticker as
# an alias. This is reference data: it carries no price, and the bond is
# built from it rather than typed out a second time.
market = curves.with_securities([SPEC])
bond = market.security(ISIN).to_bond()
print(f"held under           {ISIN}, also known as {TICKER}")
assert market.security(TICKER) == market.security(ISIN)

# --- 3. The clean quote as a market input ------------------------------------
# Binding the quote stores the price and pins the flat spread it implies, in
# one step, so the two cannot disagree. The market lists both: the observed
# quote, and the spread a valuation reads. That spread is the z-spread of the
# quote over the swap curve, and with it pinned there is nothing left to find.
quoted = market.with_bond_quote(ISIN, QUOTE, hlx.bonds.BondMeasure.CleanPrice)
value, measure = quoted.bond_quote(ISIN)
z = hlx.bonds.z_spread(bond, market, QUOTE, "clean")
residual = hlx.bonds.z_spread(bond, quoted, QUOTE, "clean", security_spread=ISIN)
print(f"quote held           {value:.2f} {measure}")
print(f"spread derived       {z * 10_000:.4f} bp")
print(f"residual spread      {abs(residual) * 10_000:.8f} bp")
assert (value, measure) == (QUOTE, hlx.bonds.BondMeasure.CleanPrice)
assert quoted.has(hlx.MarketKind.BondQuote, ISIN) and quoted.has(hlx.MarketKind.SecuritySpread, ISIN)
assert abs(residual) < 1e-8
assert z > 0.0, "the issuer pays over the risk-free curve"

# --- 4. The bond values to its quote -----------------------------------------
# A bond reads the spread pinned under the key it declares. Declaring the
# identifier is what ties it to the quote: it values to the clean price plus
# the coupon accrued to settlement, the cash that changes hands per 100.
settlement = bond.settlement_date(MARKET_DATE)
dirty = QUOTE + bond.accrued(settlement)
on_quote = hlx.products.callable_bond(bond, [], security_spread=ISIN)
priced = on_quote.npv(quoted)
print(f"cash per 100         {dirty:.6f}")
print(f"value on the market  {priced:.6f}")
assert settlement == MARKET_DATE
assert abs(priced - dirty) < 1e-6

# --- 5. A quote under an alias lands on the security -------------------------
# A source may know the bond by its ticker. The quote is resolved through the
# reference data and held under the canonical identifier, so one security
# never holds two quotes and the bond above still finds its spread.
by_ticker = market.with_bond_quote(TICKER, QUOTE, hlx.bonds.BondMeasure.CleanPrice)
assert by_ticker.bond_quote(ISIN) == quoted.bond_quote(ISIN)
assert abs(on_quote.npv(by_ticker) - priced) < 1e-9
print(f"bound by ticker      {by_ticker.bond_quote(TICKER)[0]:.2f} under {ISIN}")

# --- 6. A spread key that is not the identifier gets no quote ----------------
# The link from a bond to its quote is the key alone. A bond that declares
# its identifier demands that security's quote from a source; one that
# declares any other key is listed as unresolved, naming the key, because no
# quote would ever be pinned where it reads.
keyed = market.demand(hlx.Book().add("BOND-1", on_quote, 1.0))
off_key = hlx.products.callable_bond(bond, [], security_spread="HARBORLINE")
unkeyed = market.demand(hlx.Book().add("BOND-1", off_key, 1.0))
reasons = list(unkeyed.unresolved["reason"])
print(f"demanded by its id   {keyed.bond_quotes}")
print(f"under another key    {reasons[0]}")
assert keyed.bond_quotes == [ISIN]
assert unkeyed.bond_quotes == [] and "HARBORLINE" in reasons[0]
