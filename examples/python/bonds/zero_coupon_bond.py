"""A zero-coupon bill at the 2 November 2026 close: one payment, several yields.

What it is
    A short-dated government discount bill: the buyer pays a price below the
    face at settlement and receives the face at maturity, nothing in between.
    The bill desk trades it on a discount yield, sells it to money-market
    funds on a money-market yield, and compares it with coupon bonds on a
    bond-equivalent yield. All three describe the one price.

Convention
    A euro bill quotes a discount yield `d` taken on the face over ACT/360:
    price = 1 - d x days/360. The money-market yield is the same interest
    earned on the price instead of the face, so it is always higher. The
    bond-equivalent yield compounds twice a year on ACT/365 Fixed, the basis a
    coupon bond's yield is read on. Which yield the market *quotes* is fixed by
    the vendor calculation method the security books under (108 here, a
    euro-area discount bill): the security master owns that, not the caller.

What it shows
    1. one discount yield, read as a price and three yields;
    2. the calculation method decides which yield the market quotes;
    3. a method that books coupons is refused for a zero;
    4. the bill against the €STR curve: a purchase, its par yield, and short;
    5. price falls as the discount yield rises, and the yields stay ordered.

Market
    `EUR_CLOSE` (made-up €STR and EURIBOR par closes) from the shared `market`
    module. The bill itself is made-up data for illustration, not a market
    record: a fictional six-month euro-area bill.

Run (from examples/python)
    python -m bonds.zero_coupon_bond
    cargo run -p helixio-examples --example bonds-zero_coupon_bond
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, MARKET_DATE

# Made-up data for illustration, not a market record: a six-month euro bill
# bought at the close for standard T+2 settlement, struck at a 2.31% discount
# yield on five million of face.
SETTLEMENT = dt.date(2026, 11, 4)
MATURITY = dt.date(2027, 5, 5)
FACE = 5_000_000.0
DISCOUNT_YIELD = 0.0231
DAYS = (MATURITY - SETTLEMENT).days

# --- 1. One discount yield, read as a price and three yields --------------------
# The desk books the bill on the one number it trades: the discount yield. The
# price per unit of face is 1 - d x days/360, so the buyer pays the face less a
# "discount" computed as simple interest on the face. That understates the
# return, because the buyer only lends the price: the money-market yield is
# the same dollar of interest earned on the price, (1 - p) / (p x tau), and is
# therefore always above the discount yield. The bond-equivalent yield
# restates the bill as if it were a semiannual coupon bond, on ACT/365 Fixed,
# so a portfolio manager can line it up against the curve of coupon bonds.
bill = hlx.products.zero_coupon_bond(
    "EUR", 108, SETTLEMENT, MATURITY, face=FACE, discount_yield=DISCOUNT_YIELD, day_count=hlx.dates.DayCountFraction.Act360
)
bill_quotes = hlx.bonds.zero_coupon_quotes(bill)
price, discount_yield, money_market = bill_quotes.unit_price, bill_quotes.discount_yield, bill_quotes.money_market_yield
bey, quoted = bill_quotes.bond_equivalent_yield, bill_quotes.quoted_yield
tau, tau_365 = DAYS / 360.0, DAYS / 365.0
print(f"days to maturity    {DAYS}")
print(f"price per 100       {price * 100:.6f}")
print(f"cash for the face   {price * FACE:,.2f}")
print(f"discount yield      {discount_yield:.6%}")
print(f"money-market yield  {money_market:.6%}")
print(f"bond-equivalent     {bey:.6%}")
print(f"quoted yield        {quoted:.6%}")
assert discount_yield == DISCOUNT_YIELD
assert abs(price - (1.0 - DISCOUNT_YIELD * tau)) < 1e-15, "price is 1 - d x tau on ACT/360"
assert abs(money_market - (1.0 - price) / (price * tau)) < 1e-14, "the same interest, earned on the price"
assert abs(bey - 2.0 * (price ** (-1.0 / (2.0 * tau_365)) - 1.0)) < 1e-14, "semiannual on ACT/365F"
assert money_market > discount_yield, "interest on the price beats interest on the face"
# Method 108 quotes simple interest on the price: its quoted yield is the
# money-market yield.
assert quoted == money_market

# --- 2. The calculation method decides which yield the market quotes ---------
# The same discount yield booked under three vendor methods. A euro bill (108)
# and a Japanese treasury discount bill (127) both quote a simple
# money-market yield; a Norwegian government zero (273) quotes an annually
# compounded yield instead. There is no argument to override this: a caller
# who could pass a convention could contradict the security master. Here the
# three are booked on ACT/365 Fixed so only the method differs.
quotes = {}
for code, currency in [(108, "EUR"), (127, "JPY"), (273, "NOK")]:
    zero = hlx.products.zero_coupon_bond(
        currency, code, SETTLEMENT, MATURITY, face=FACE, discount_yield=DISCOUNT_YIELD, day_count=hlx.dates.DayCountFraction.Act365Fixed
    )
    quotes[code] = hlx.bonds.zero_coupon_quotes(zero)
    print(f"method {code} ({currency})  price {quotes[code].unit_price * 100:.6f}  quoted {quotes[code].quoted_yield:.6%}")
for code, read in quotes.items():
    p, simple, q = read.unit_price, read.money_market_yield, read.quoted_yield
    if code == 273:
        assert abs(q - (p ** (-1.0 / tau_365) - 1.0)) < 1e-14, "annual compounding on ACT/365F"
    else:
        assert q == simple, "a simple-yield method quotes the money-market yield"
# Under one year, annual compounding needs a higher rate than simple interest
# to earn the same pull to par.
assert quotes[273].quoted_yield > quotes[273].money_market_yield

# --- 3. A method that books coupons is refused for a zero ---------------------
# Method 999 is not a discount-quoted method. Booking a zero under it would
# leave the bill with a yield convention it cannot honour, so the constructor
# refuses rather than price something no desk would recognise.
try:
    hlx.products.zero_coupon_bond("USD", 999, SETTLEMENT, MATURITY, face=FACE, discount_yield=DISCOUNT_YIELD)
except ValueError as refused:
    print("method 999 refused:", refused)
else:
    raise AssertionError("a coupon method must be refused for a zero")

# --- 4. The bill against the €STR curve --------------------------------------
# Off the curve the bill is a purchase: pay the price on the settlement date,
# receive the face at maturity, both discounted on €STR (the collateral rate
# a repo-funded desk is charged). Its value today is the face times the gap
# between the two discounted amounts. The par discount yield is the one that
# makes that gap zero: the forward discount from settlement to maturity,
# restated as a discount yield. A short position is the same flows reversed.
market = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("EUR", EUR_CLOSE)
estr = market.curve("discount(EUR)")
value = bill.npv(market)
par = bill.par_rate(market)
at_par = hlx.products.zero_coupon_bond(
    "EUR", 108, SETTLEMENT, MATURITY, face=FACE, discount_yield=par, day_count=hlx.dates.DayCountFraction.Act360
)
short = hlx.products.zero_coupon_bond(
    "EUR", 108, SETTLEMENT, MATURITY, face=FACE, discount_yield=DISCOUNT_YIELD, day_count=hlx.dates.DayCountFraction.Act360, position=hlx.products.Position.Short
)
print(f"value held          {value:,.2f}")
print(f"par discount yield  {par:.6%}")
print(f"value at par        {at_par.npv(market):,.2f}")
print(f"value held short    {short.npv(market):,.2f}")
df_settle, df_maturity = estr.discount(SETTLEMENT), estr.discount(MATURITY)
assert abs(value - FACE * (df_maturity - price * df_settle)) < 1e-6, "face at maturity less price at settlement"
assert abs(par - (1.0 - df_maturity / df_settle) / tau) < 1e-14, "the forward discount as a discount yield"
assert abs(at_par.npv(market)) < 1e-6, "struck at par, worth nothing"
assert short.npv(market) == -value
# Bought at a discount yield below par, the bill is dear: the buyer overpays.
assert (DISCOUNT_YIELD < par) == (value < 0.0)

# --- 5. Price falls as the discount yield rises -----------------------------
# A ladder of discount yields around the trade. The price moves one for one
# with the yield times the year fraction (it is linear in d), while the
# money-market and bond-equivalent yields stay above it at every level.
print("discount   price per 100   money-market   bond-equivalent")
ladder = []
for bp in (-50, -25, 0, 25, 50):
    d = DISCOUNT_YIELD + bp / 10_000
    zero = hlx.products.zero_coupon_bond(
        "EUR", 108, SETTLEMENT, MATURITY, face=FACE, discount_yield=d, day_count=hlx.dates.DayCountFraction.Act360
    )
    read = hlx.bonds.zero_coupon_quotes(zero)
    p, mm, be = read.unit_price, read.money_market_yield, read.bond_equivalent_yield
    ladder.append(p)
    print(f"{d:8.4%}   {p * 100:13.6f}   {mm:12.6%}   {be:15.6%}")
    assert mm > d and be > d
assert all(a > b for a, b in zip(ladder, ladder[1:])), "price falls as the yield rises"
steps = {round(a - b, 12) for a, b in zip(ladder, ladder[1:])}
assert len(steps) == 1, "linear in the discount yield: equal steps in price"
