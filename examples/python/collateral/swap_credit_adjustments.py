"""CVA and DVA of one uncollateralised SOFR swap, in five steps.

What it is
    A clean value assumes both parties pay. Without collateral, a swap worth
    something to the bank is lost in part if the client defaults, and the other
    way round. CVA is the expected loss on the client's default and DVA the
    expected gain on the bank's own. The adjusted value is clean - CVA + DVA.

Convention
    At each fixed-leg boundary the client owes the value of the swap left, if
    that is positive. For a bank paying fixed, that is a payer swaption struck
    at the swap's own rate, and what the bank owes is the receiver. Until the
    first boundary the exposure is today's clean value. Whoever defaults first
    closes the trade. Defaults are independent of rates, nothing is netted and
    no margin is held.

What it shows
    1. a USD market with swaption vols and a credit curve for each party;
    2. the report, one row per default interval;
    3. the rows add up to the totals, and the clean value does not move;
    4. the swap's own rate matters: a par swap has other adjustments;
    5. the client sees the same trade with CVA and DVA exchanged, and a
       margined request is refused.

Market
    `USD_SOFR_CLOSE` (made-up par closes) from the shared `market` module. The
    vols, hazard rates, recoveries and trade terms below are made-up data for
    illustration, not a market record.

Run (from examples/python)
    python -m collateral.swap_credit_adjustments
    cargo run -p helixio-examples --example collateral-swap_credit_adjustments
"""

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

BANK, CLIENT = "BANK/SeniorUnSec/XR14/USD", "CLIENT/SeniorUnSec/XR14/USD"
NOTIONAL = 10e6
RATE = 0.0300


def swap(rate, side):
    """A five-year SOFR swap at `rate`."""
    return (
        hlx.templates.get("USD-SOFR-OIS")
        .swap(MARKET_DATE)
        .with_maturity("5Y")
        .with_notional(NOTIONAL)
        .with_fixed_rate(rate)
        .with_side(side)
        .build()
    )


# --- 1. Mark the market ----------------------------------------------------------
# Each credit curve is pinned with the recovery its hazard rate assumes. The
# client is the weaker credit: a 3% yearly default intensity against 1%.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_swaption_vols("USD", hlx.vols.RateVolSurface(
        [1.0, 5.0], [1.0, 5.0], [[0.0110, 0.0101], [0.0104, 0.0100]], hlx.vols.VolConvention.Normal))
    .with_credit_curve(BANK, hlx.curves.SurvivalCurve.flat_hazard(MARKET_DATE, 0.01), 0.4)
    .with_credit_curve(CLIENT, hlx.curves.SurvivalCurve.flat_hazard(MARKET_DATE, 0.03), 0.4)
)

# --- 2. Report the adjustments -----------------------------------------------------
# The swap cannot say whether it is secured or netted, so the request does.
trade = swap(RATE, hlx.products.Side.Payer)
report = hlx.risk.swap_credit_adjustments(
    trade, market, reporting_party=BANK, counterparty=CLIENT, margin=None, netted_with=[],
)
rows = report.records().to_dict()
print("start       end         client owes    bank owes        CVA        DVA")
for start, end, owed, owing, cva, dva in zip(
    rows["start"], rows["end"], rows["positive_exposure"], rows["negative_exposure"], rows["cva"], rows["dva"]
):
    print(f"{start}  {end}  {owed:>11,.2f}  {owing:>11,.2f}  {cva:>9,.2f}  {dva:>9,.2f}")

# --- 3. Reconcile ------------------------------------------------------------------
print(f"clean {report.clean_npv:,.2f}  CVA {report.cva:,.2f}  DVA {report.dva:,.2f}  adjusted {report.adjusted_npv:,.2f}")
assert abs(sum(rows["cva"]) - report.cva) < 1e-6 and abs(sum(rows["dva"]) - report.dva) < 1e-6
assert abs(report.clean_npv - report.cva + report.dva - report.adjusted_npv) < 1e-6
assert report.clean_npv == trade.npv(market), "the clean value is the swap's own"

# --- 4. The contractual rate matters -------------------------------------------------
# A par swap is worth nothing to either party today. This one pays less than
# par, so the client owes more and the par swap understates its CVA.
par = trade.par_rate(market)
at_par = hlx.risk.swap_credit_adjustments(
    swap(par, hlx.products.Side.Payer), market, reporting_party=BANK, counterparty=CLIENT, margin=None, netted_with=[],
)
print(f"at par {par:.4%}: CVA {at_par.cva:,.2f}  DVA {at_par.dva:,.2f}")
assert at_par.cva < report.cva and at_par.dva > report.dva

# --- 5. The other side, and a margined request ---------------------------------------
client = hlx.risk.swap_credit_adjustments(
    swap(RATE, hlx.products.Side.Receiver), market, reporting_party=CLIENT, counterparty=BANK, margin=None, netted_with=[],
)
print(f"client: clean {client.clean_npv:,.2f}  CVA {client.cva:,.2f}  DVA {client.dva:,.2f}")
assert abs(client.cva - report.dva) < 1e-6 and abs(client.dva - report.cva) < 1e-6
try:
    hlx.risk.swap_credit_adjustments(
        trade, market, reporting_party=BANK, counterparty=CLIENT, margin=hlx.MarginAgreement(), netted_with=[],
    )
except ValueError as refused:
    print("margined:", refused)
else:
    raise AssertionError("a margined swap needs a margin model")
