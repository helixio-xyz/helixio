"""A bond total return swap: a bond's return for a funding leg, in seven steps.

What it is
    In a total return swap (TRS) on a bond, the total-return receiver gets
    everything the bond earns, its coupons and its price change, as if it
    owned it, and pays the payer a funding rate on the cash the bond would
    have cost. It is synthetic ownership: a hedge fund gets the bond's exposure
    without buying or financing it, and a dealer who holds the bond hedges it
    and earns the funding. The funding rate is projected on the collateral
    curve plus a margin. The bond is carried on the repo curve.

Convention
    The swap resets on a schedule (quarterly here). Each period the receiver
    is paid the bond's clean price change over the period plus the coupons
    paid in it, per its notional, and pays funding on the financed cash,
    notional x opening dirty price / 100, accruing Act/360 on the collateral
    forward plus the funding margin. At each reset the price is
    struck again, so a swap whose reset has passed needs the price struck
    then. Supply a clean-price fixing or restate from the reset.

What it shows
    1. the rates curve;
    2. the GC repo curve that carries the bond;
    3. the swap struck at today's price: its rows add up to its value;
    4. the payer of the total return is the receiver's mirror;
    5. the fair funding margin, and a margin's cost by hand;
    6. past a reset, supply the published clean price;
    7. restated with fixed-margin funding, a point of margin by hand.

Market
    `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared `market` module.
    The GC repo spread, the bond, the reset dates, the restated price and the
    margins are made-up data for illustration, not a market record.

Run (from examples/python)
    python -m financing.bond_trs
    cargo run -p helixio-examples --example financing-bond_trs
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

# Made-up data for illustration, not a market record. GC repo 12bp under SOFR;
# a 4.5% note maturing May 2035; a one-year swap on 10 million resetting
# quarterly; and, for the restatement, the price struck at the February reset.
GC_SPREAD = [(dt.date(2027, 11, 2), -0.0012)]
NOTIONAL = 10_000_000.0
RESETS = [dt.date(2026, 11, 2), dt.date(2027, 2, 2), dt.date(2027, 5, 3), dt.date(2027, 8, 2), dt.date(2027, 11, 2)]
LATER, STRUCK_IN_FEBRUARY = dt.date(2027, 3, 1), 103.50


def market_on(day):
    """The close's rates and GC repo, as seen on `day`."""
    return (
        hlx.MarketContext(day)
        .with_fixings(USD_SOFR_PRINTS)
        .with_recipe_quotes("USD", USD_SOFR_CLOSE)
        .with_repo_spread("USGC", hlx.curves.RepoSpreadCurve(day, GC_SPREAD), "discount(USD)")
    )


def trs(initial_price, resets=RESETS, **terms):
    """A total return swap on the note, received, with GC bond carry."""
    return hlx.products.bond_total_return_swap(
        bond, notional=NOTIONAL, initial_price=initial_price, reset_schedule=resets, repo_key="USGC", **terms
    )


# --- 1. Mark the rates curve ---------------------------------------------------
# The swap's payments discount on USD SOFR OIS.
rates = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
)
print("rates:", rates.contents()[:2])

# --- 2. The repo curve ------------------------------------------------------------
# The repo curve carries the bond. Unnamed floating funding uses the
# collateral curve for projection.
market = market_on(MARKET_DATE)
print(f"GC repo discount to a year {market.repo_discount('USGC', RESETS[-1]):.8f}")

# --- 3. The swap struck at today's price ---------------------------------------------
# Struck at the bond's clean price today, carried on repo. Each Return row is
# a period's price change plus coupons on the notional; each Funding row is
# the funding rate on the financed cash for the period. The rows' present values
# add up to the swap's value.
bond = hlx.products.fixed_rate_bond(
    "USD", dt.date(2025, 5, 15), dt.date(2035, 5, 15), coupon=0.045, frequency=hlx.dates.Frequency.SemiAnnual, day_count=hlx.dates.DayCountFraction.ActActIcma
)
spot = hlx.bonds.forward_price(bond, market, MARKET_DATE, hlx.bonds.PriceBasis.Clean, repo_key="USGC")
swap = trs(spot)
position = trs(spot, independent_amount=0.20)
book = hlx.Book([("TRS", position, 1.)], market=market)
report = book.financing_report(market, by="counterparty", counterparties={"TRS": "A"}).to_dict()
assert {"exposure", "repo_dv01", "bond_dv01", "funding_spread01"} <= set(report["measure"])
priced = book["TRS"].lifecycle.unwind_at_market(market, notional=NOTIONAL / 4, cost_basis_usd=0.)
assert priced.quantity == .75
successor = priced.lifecycle.reset_trs(RESETS[1], [STRUCK_IN_FEBRUARY])
assert successor.quantity == .75 and len(successor.lifecycle.events(as_of=RESETS[1])) == 0
balances = book.risk().financing_risk(opening=market).to_dict()
assert balances["cash_out"] == balances["exposure"]
margined = book.financing_risk(
    opening=market, margin=hlx.MarginAgreement(counterparty_threshold=10000.),
    variation_margin={"TRS": 5000.}, pending_margin={"TRS": 2000.}).to_dict()
assert margined["net_exposure"][0] == balances["cash_out"][0] - 5000.
assert margined["margin_call"][0] == balances["cash_out"][0] - 17000.
# One day of USD funding at 3.6% on ten million costs the receiver 1,000.
daily = trs(spot, funding_notional=NOTIONAL, funding_rate=.036, funding_valuation=hlx.products.FundingValuation.Accrual)
pnl = hlx.Book([("daily", daily, 1.)]).financing_pnl(
    market, market_on(dt.date(2026, 11, 3))).to_dict()
assert abs(pnl["funding_accrual"][0] + 1000.) < 1e-7
assert abs(pnl["residual"][0]) < 1e-7
# Close one quarter, with an agreed USD gain paid two days later.
reduced = book["TRS"].lifecycle.unwind(
    effective_date=RESETS[1], settlement_date=dt.date(2027, 2, 4),
    notional=NOTIONAL / 4, settlement_usd=12500., cost_basis_usd=0.)
assert reduced.quantity == .75
assert reduced.lifecycle.at(as_of=RESETS[0]).quantity == 1.
history = hlx.Book([reduced]).financing_lifecycle()
assert history.events(as_of=RESETS[1]).to_dict()["pending_usd"] == [12500.]
secured = hlx.bonds.trs_funding(position, mtm_move=500.0)
assert secured["exposure"] == secured["cash_out"] + 500.0
assert abs(secured["cash_out"] - .80 * secured["funding_amount"]) < 1e-6
# The receiver posts the haircut. A full pass-through pays the entire dirty price.
# USD bond, EUR funding at 0.92 EUR per USD at inception.
cross_market = (market.with_discount("EUR", hlx.curves.DiscountCurve.flat(MARKET_DATE, .02))
                .with_fx_rates([("EUR", "USD", 1.08)]))
cross = trs(spot, funding_currency="EUR", fx_rate=.92)
print(f"EUR-funded TRS PV {cross.npv(cross_market):.2f}")
partial = trs(spot, haircut=0.10)
full = trs(spot, subproduct=hlx.products.TrsFunding.FullyFunded)
amounts = hlx.bonds.trs_funding(partial)
assert abs(amounts["financed_amount"] - .90 * amounts["dirty_value"]) < 1e-6
assert hlx.bonds.trs_funding(full)["financed_amount"] == 0
print(f"Partial funding {amounts['funding_amount']:.2f}, fully funded PV {full.npv(market):.2f}")
# Switch the horizon without changing how the bond forward is priced.
for horizon in hlx.products.ReinvestmentHorizon.members():
    reinvested = trs(spot, coupon_treatment=hlx.products.TrsCouponTreatment.Reinvested, reinvestment_horizon=horizon)
    print(f"{horizon} reinvested PV {reinvested.npv(market):.2f}")
table = swap.cashflow_records(market)
print(table)
rows = table.to_dict()
financed = [n for kind, n in zip(rows["kind"], rows["notional"]) if kind == "Funding"]
print(f"struck at {spot:.6f}: value to the receiver {swap.npv(market):,.2f}")
assert all(abs(n - NOTIONAL * (spot + bond.accrued(RESETS[0])) / 100.0) < 1e-6 for n in financed), "funding on the financed cash"
assert abs(sum(rows["pv"]) - swap.npv(market)) < 1e-6

# --- 4. Receiver and payer --------------------------------------------------------------
# The dealer paying the total return holds every row with the sign turned.
payer = trs(spot, side="payer")
print(f"payer {payer.npv(market):,.2f}")
assert payer.npv(market) == -swap.npv(market)

# --- 5. The fair funding margin -------------------------------------------------------------
# The par spread is the funding margin over the collateral forward at which the swap is worth
# nothing: the price of the synthetic ownership. Each basis point of margin
# costs the receiver the financed cash x the period's Act/360 fraction,
# discounted from each funding payment.
fair = swap.par_spread(market)
print(f"fair funding margin {fair * 1e4:+.2f}bp; restruck {trs(spot, funding_margin=fair).npv(market):.6f}")
assert abs(trs(spot, funding_margin=fair).npv(market)) < 1e-6
annuity = sum(
    n * tau * df
    for kind, n, tau, df in zip(rows["kind"], rows["notional"], rows["year_fraction"], rows["discount_factor"])
    if kind == "Funding"
)
ten = trs(spot, funding_margin=0.0010).npv(market) - swap.npv(market)
print(f"10bp of margin {ten:,.2f}, by hand {-0.0010 * annuity:,.2f}")
assert abs(ten + 0.0010 * annuity) < 1e-6

# --- 6. Past a reset ---------------------------------------------------------------------
# On 1 March the February reset has passed: the price struck then is history
# the market does not hold. The swap is refused, naming the reset to restate
# from.
later = market_on(LATER)
try:
    swap.npv(later)
except hlx.PricingError as refused:
    print("on 1 March:", refused)
    assert "2027-02-02" in str(refused)
else:
    raise AssertionError("expected a missing reset price")

# A published clean price preserves the original funding and schedule.
indexed = trs(spot, reset_price_index="BOND-UST", funding_rate=.04,
              require_settlement_fixings=True)
assert hlx.bonds.trs_settlement_fixings(indexed, RESETS[0], RESETS[1]) == [
    ("BOND-UST", RESETS[1])]
fixed = later.with_fixings([("BOND-UST", RESETS[1], STRUCK_IN_FEBRUARY)])
assert indexed.fixings_needed(LATER) == [("BOND-UST", RESETS[1])]
assert abs(sum(indexed.cashflow_records(fixed).to_dict()["pv"]) - indexed.npv(fixed)) < 1e-6

# --- 7. Restated, with fixed-margin funding ------------------------------------------------
# Restated from the February reset at the price struck then. Its first funding
# period has begun, so it is booked here with fixed funding, the margin alone
# (zero gearing on the floating rate), known in advance. A point less margin saves
# the financed cash, including accrued interest, one point a year over each
# remaining period, paid at its end and discounted there.
restated = RESETS[1:]
four = trs(STRUCK_IN_FEBRUARY, restated, funding_gearing=0.0, funding_margin=0.04).npv(later)
three = trs(STRUCK_IN_FEBRUARY, restated, funding_gearing=0.0, funding_margin=0.03).npv(later)
saving = sum(
    NOTIONAL * (STRUCK_IN_FEBRUARY + bond.accrued(restated[0])) / 100.0 * 0.01 * (end - start).days / 360.0 * later.discount_factor("USD", end)
    for start, end in zip(restated, restated[1:])
)
print(f"restated at 4%: {four:,.2f}; a point less margin {three - four:,.2f}, by hand {saving:,.2f}")
assert abs((three - four) - saving) < 1e-6
