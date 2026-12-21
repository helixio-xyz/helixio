"""A single-name credit default swap, marked from par spreads, in eight steps.

What it is
    A credit default swap (CDS) is insurance on a company's debt. The
    protection buyer pays a running coupon on the notional every quarter; if
    the reference entity suffers a credit event (bankruptcy, failure to pay,
    restructuring under some clauses) before maturity, the seller pays the
    buyer the loss on the notional, notional x (1 - recovery), and the coupons
    stop. A credit desk marks each name it trades from the par spreads dealers
    quote, then values and risks its contracts on that mark.

Convention
    The standard North American contract (the 2009 "Big Bang" protocol):
    every contract pays a fixed coupon, 100bp or 500bp, quarterly on the 20th
    of March, June, September and December (rolled to a business day),
    accruing Act/360. Maturities roll to the next 20 June or 20 December. The
    gap between the fixed coupon and the market's par spread changes hands
    upfront, at cash settlement three business days after the trade. A new
    contract pays a full first coupon and is handed back the accrual from the
    last coupon date (the rebate). Protection runs from the day after the
    trade. The name's credit is keyed by its full identity, ENTITY / SENIORITY
    / DOCUMENTATION CLAUSE / CURRENCY, so each tier of an issuer is a curve of
    its own.

What it shows
    1. the rates curve the credit sits on;
    2. a survival curve solved from par spreads, every quote priced back;
    3. a standard five-year contract at the 100bp coupon, and its upfront;
    4. the cashflows behind the value, which add up to it;
    5. buyer and seller are mirrors, and a contract at par is worth nothing;
    6. the premium accrued to default, paid or not;
    7. another tier of the same issuer reads another curve;
    8. credit risk: CS01 against a bump, and the par-spread ladder.

Market
    `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared `market` module.
    The name's par spreads and recoveries below are made-up data for
    illustration, not a market record; the reference entity is fictional.

Run (from examples/python)
    python -m credit.cds
    cargo run -p helixio-examples --example credit-cds
"""

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

# Made-up data for illustration, not a market record. A fictional freight
# company, Northwind Freight, quoted on its senior unsecured debt under the XR14
# clause (no restructuring credit event), in USD: par spreads by tenor in years,
# upward sloping as a healthy investment-grade name's are, and the 40% recovery
# the dealers' quotes assume for senior unsecured debt.
NAME = "NORTHWIND"
SENIOR = "NORTHWIND/SeniorUnSec/XR14/USD"
SUBORDINATED = "NORTHWIND/SubTier2/XR14/USD"
PAR_SPREADS = [(1, 0.0045), (3, 0.0072), (5, 0.0098), (7, 0.0114), (10, 0.0127)]
RECOVERY, SUB_RECOVERY = 0.40, 0.20
NOTIONAL, COUPON = 10_000_000.0, 0.0100

# --- 1. Mark the rates curve ---------------------------------------------------
# A CDS is a credit contract, but its cashflows still need discounting: the
# premium coupons and the default payment are dollars at future dates. The
# market discounts them on the USD SOFR OIS curve, the curve for cash
# collateralised in USD, as a cleared or CSA-backed CDS is.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
)
print("rates:", market.contents()[:2])

# --- 2. Mark the name from par spreads -----------------------------------------
# Dealers quote a name as the par spread for each standard maturity: the
# running coupon at which the contract would be worth nothing. The desk turns
# those quotes into a survival curve, the probability that the name has not
# defaulted by each date, by the market's standard bootstrap (the ISDA model:
# piecewise-flat hazard between the quoted maturities). Each calibration instrument is a standard
# contract struck at its own par spread, so the solved curve must price every
# one of them back to zero. The recovery is part of the mark: the same spreads
# with a different recovery imply a different hazard.
ladder = []
for years, spread in PAR_SPREADS:
    calibration_instrument = hlx.products.credit_default_swap(MARKET_DATE, NAME, "USD", f"{years}Y", notional=1.0, coupon=spread)
    ladder.append((dict(calibration_instrument.contract_dates())["maturity"], calibration_instrument, spread))
solved = hlx.calibration.survival(MARKET_DATE, ladder, discount=market.curve("discount(USD)"), recovery=RECOVERY)
market = market.with_credit_curve(SENIOR, solved.curve(), recovery=RECOVERY)
for maturity, calibration_instrument, spread in ladder:
    print(f"  {maturity}  quote {spread * 1e4:6.2f}bp  reprices at {calibration_instrument.par_spread(market) * 1e4:6.2f}bp")
    assert abs(calibration_instrument.par_spread(market) - spread) < 1e-10, "every quote prices back"
_, recovery = market.credit_curve(SENIOR)
assert recovery == RECOVERY

# --- 3. A standard five-year contract at 100bp ---------------------------------
# The desk buys five years of protection on 10 million at the standard 100bp
# coupon. Its maturity rolls to 20 December 2031; protection starts the day
# after the trade. The name's five-year par spread is 98bp, so the buyer pays
# a little more running coupon than the protection is worth: the contract has
# a small negative value to the buyer, and that value is the upfront the buyer
# is paid at settlement to enter it.
cds = hlx.products.credit_default_swap(MARKET_DATE, NAME, "USD", "5Y", notional=NOTIONAL, coupon=COUPON)
dates = dict(cds.contract_dates())
npv, par = cds.npv(market), cds.par_spread(market)
# Keep the calibrated curve fixed to isolate the accrual convention.
# Direct numerics ("none") can lose precision near zero.
settings = hlx.credit.IsdaCdsConfig.no_bias_piecewise()
comparison = cds.diagnostics(market, cds_config=settings)
assert comparison.cds_config == settings
assert abs(comparison.npv() - cds.npv(market, cds_config=settings)) < 1e-8
print(f"{settings.accrual_bias} bias, {settings.forwards_in_coupon_period} forwards, PV change {comparison.npv() - npv:.4f}")
print(f"effective {dates['effective']}  maturity {dates['maturity']}")
print(f"5Y at 100bp: value to the buyer {npv:,.2f}, par spread {par * 1e4:.2f}bp")
assert (dates["maturity"].month, dates["maturity"].day) == (12, 20)
assert abs(par - 0.0098) < 1e-10, "the 5Y contract is the 5Y quote"
assert (npv < 0.0) == (par < COUPON), "paying above par costs the buyer"

# --- 4. The cashflows behind the value -----------------------------------------
# The premium leg is one row per quarterly coupon, notional x 100bp x Act/360
# fraction, each discounted and weighted by the chance the name survives to
# pay it. The protection leg is one row per period, the loss given default,
# notional x (1 - recovery), weighted by the chance of default inside it. The
# accrual-on-default row is the premium owed for the part of a period before
# a default; the rebate is the accrual since the last coupon date, handed back
# at settlement because the first coupon is paid in full. The rows' present
# values add up to the contract's value.
table = cds.cashflow_records(market)
flows = table.to_dict()
print(table)
for kind, tau, rate, amount in zip(flows["kind"], flows["year_fraction"], flows["rate"], flows["amount"]):
    if kind == "Premium":
        assert abs(amount - NOTIONAL * rate * tau) < 1e-6
assert "Rebate" in flows["kind"] and "Protection" in flows["kind"]
assert abs(sum(flows["pv"]) - npv) < 1e-6

# --- 5. Buyer and seller, and a contract at par --------------------------------
# The seller of protection holds the same contract from the other side, so its
# value is the buyer's with the sign turned. A contract struck at the par
# spread balances its two legs exactly and is worth nothing to either side.
seller = hlx.products.credit_default_swap(
    MARKET_DATE, NAME, "USD", "5Y", notional=NOTIONAL, coupon=COUPON, side=hlx.credit.ProtectionSide.Seller
)
fair = hlx.products.credit_default_swap(MARKET_DATE, NAME, "USD", "5Y", notional=NOTIONAL, coupon=par)
print(f"seller {seller.npv(market):,.2f}  at par {fair.npv(market):.2e}")
assert seller.npv(market) == -npv
assert abs(fair.npv(market)) < 1e-6

# --- 6. The premium accrued to default -----------------------------------------
# On a default between coupon dates the buyer owes the premium accrued since
# the last one. The standard settles it in proportion to the days accrued; an
# older approximation pays half a period's worth; some bespoke contracts pay
# none. Paying none, the buyer's premium leg is cheapest and its value the
# highest; the halfway rule sits close to the proportional one.
proportional = cds.npv(market)
halfway = hlx.products.credit_default_swap(
    MARKET_DATE, NAME, "USD", "5Y", notional=NOTIONAL, coupon=COUPON, accrual_on_default=hlx.credit.AccrualOnDefault.Halfway
).npv(market)
none = hlx.products.credit_default_swap(
    MARKET_DATE, NAME, "USD", "5Y", notional=NOTIONAL, coupon=COUPON,
    accrual_on_default=hlx.credit.AccrualOnDefault.NoAccrual,
).npv(market)
print(f"accrual on default: proportional {proportional:,.2f}  halfway {halfway:,.2f}  none {none:,.2f}")
assert none > proportional
assert abs(halfway - proportional) < (none - proportional) / 10.0

# --- 7. Another tier of the same issuer -----------------------------------------
# Subordinated (Tier 2) debt of the same company defaults at the same moment
# as the senior debt but recovers less, so its protection is worth more. It is
# a separate credit identity with its own curve: a market holding only the
# senior curve refuses the subordinated contract, naming the key it lacks.
junior = hlx.products.credit_default_swap(
    MARKET_DATE, "NORTHWIND/SubTier2/XR14", "USD", "5Y", notional=NOTIONAL, coupon=COUPON
)
try:
    junior.npv(market)
except hlx.HelixError as refused:
    print("senior curve only:", refused)
    assert SUBORDINATED in str(refused)
else:
    raise AssertionError("a contract on another tier must read its own curve")
# Pinned on the senior's survival curve (one company, one default time) with
# the lower recovery subordinated holders expect, the subordinated name is
# wider: the same default probability, a larger loss given default.
tiers = market.with_credit_curve(SUBORDINATED, solved.curve(), recovery=SUB_RECOVERY)
print(f"senior 5Y {par * 1e4:.2f}bp  subordinated 5Y {junior.par_spread(tiers) * 1e4:.2f}bp")
assert junior.par_spread(tiers) > par

# --- 8. Credit risk: CS01 and the par-spread ladder ------------------------------
# CS01 is the value change for one basis point more hazard on the name's
# curve: the buyer of protection gains when the name widens. The par ladder
# reads the same risk by the quotes on the sheet: one basis point on each par
# spread, curve rebuilt. A five-year contract's risk sits on the five-year
# quote; quotes past its maturity cannot touch it. Moving the curve by hand
# agrees with CS01 to first order.
book = hlx.Book().add("NWF-5Y-BUY", cds, 1.0)
book.attach_market(market)
report = book.report([hlx.risk.credit.CS01, hlx.risk.credit.PAR_CS01_LADDER, hlx.risk.credit.RECOVERY01])
print(report)
cs01 = report.where(measure="CS01").one("value")
bumped = book.under(hlx.Scenario("+1bp hazard").shift(f"credit({SENIOR})", 0.0001))
pnl = bumped.npv() - book.npv()
print(f"CS01 {cs01:,.2f}  against a 1bp hazard bump {pnl:,.2f}")
assert cs01 > 0.0, "protection gains as the name widens"
assert abs(pnl - cs01) < 0.01 * abs(cs01)
par_ladder = report.where(measure="PAR_CS01_LADDER")
ladder_rows = list(zip(par_ladder["date"], par_ladder["value"]))
largest = max(ladder_rows, key=lambda row: abs(row[1]))
assert largest[0] == dates["maturity"], "the 5Y quote carries the 5Y contract's risk"
assert all(abs(v) < 1e-4 for d, v in ladder_rows if d > dates["maturity"]), "no risk past maturity"
