"""Non-deliverable swaps in won and rupees at the 2 November 2026 close, in six steps.

What it is
    Where a currency cannot be freely moved offshore, its swaps trade
    non-deliverable: the coupons are computed in the local currency, but every
    payment is converted at an FX fixing and settled in dollars. A
    non-deliverable swap (NDS) is the local interest rate swap settled that
    way, here won fixed against the 3M CD rate. A non-deliverable
    cross-currency swap (NDCCS) exchanges a local fixed leg against a SOFR
    leg, the local leg settling in dollars the same way, here rupees against
    dollars. Offshore desks use them to take or hedge local rate exposure
    without holding the currency.

Convention
    `KRW-CD-NDS`: spot is one Seoul business day after the trade date;
    quarterly coupons, Act/365F, the fixed leg against 3M CD; each payment
    converted at the USD/KRW fixing two business days before it.
    `INR-USD-NDCCS`: a semi-annual INR fixed leg, Act/365F, against SOFR on
    the dollar notional; the INR coupons and final redemption converted at
    the USD/INR fixing; the agreed `fx_rate` is dollars per rupee. Both value
    in dollars: they discount on the USD curve and read the local currency's
    offshore curve, its discount under dollar collateral, marked from NDF
    outrights.

What it shows
    1. the offshore market: dollars, the spots, and each NDF-implied curve;
    2. the CD projection solved from NDS par rates, each calibration instrument repriced;
    3. a 4Y NDS between the quotes: what it reads, its par rate, the payer
       as the receiver's mirror;
    4. every won flow names its FX fixing and settles in dollars;
    5. the rupee NDCCS: its par rate, its value in dollars, leg by leg;
    6. an agreed FX rate quoted the wrong way round is refused.

Market
    `USD_SOFR_CLOSE` (made-up par closes) and `USD_SOFR_PRINTS` (synthetic)
    from the shared `market` module, plus the won and rupee spots, NDF
    outrights, KOFR and CD NDS quotes held in this file.

Run (from examples/python)
    python -m rates.non_deliverable_swaps
    cargo run -p helixio-examples --example rates-non_deliverable_swaps
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

# Made-up data for illustration, not a market record: spots, NDF outrights
# (local units per dollar), KOFR OIS and 3M CD NDS par rates.
SPOTS = [("USD", "KRW", 1412.5), ("USD", "INR", 88.10)]
KRW_NDF = {"KRW-USD-NDF": {"1M": 1410.8, "3M": 1407.2, "6M": 1402.0, "1Y": 1393.5, "2Y": 1377.0}}
INR_NDF = {"INR-USD-NDF": {"1M": 88.32, "3M": 88.74, "6M": 89.41, "1Y": 90.68, "2Y": 93.15, "3Y": 95.70}}
KOFR_OIS = {"1Y": 0.0248, "2Y": 0.0253, "5Y": 0.0266}
CD_NDS = {"2Y": 0.0281, "3Y": 0.0284, "5Y": 0.0289, "10Y": 0.0296}

KRW_NOTIONAL = 20e9

# --- 1. The offshore market ---------------------------------------------------
# Dollars from the SOFR close. Each local currency's offshore curve comes from
# its NDF outrights: an NDF settles in dollars, so its outright against the
# spot is the ratio of the local and dollar discount factors, and the recipe
# solves the local discount curve under dollar collateral ("KRW-CSA-USD")
# that makes every outright reprice.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_fx_rates(SPOTS)
    .with_recipe_quotes("KRW-CSA-USD", KRW_NDF)
    .with_recipe_quotes("INR-CSA-USD", INR_NDF)
)
print("offshore:", [e for e in market.contents() if e[0] != "fixing"])
assert {("discount", "KRW-CSA-USD"), ("discount", "INR-CSA-USD")} <= set(market.contents())

# --- 2. The CD projection from NDS par rates ----------------------------------
# The KRW recipe marks KOFR from its OIS quotes and, from the NDS quotes, the
# 3M CD projection: each NDS calibration instrument is solved against the dollar curve and the
# offshore won curve already held, which is why the offshore market is built
# first. Every calibration instrument reprices.
won = market.with_recipe_quotes("KRW", {"KRW-KOFR-OIS": KOFR_OIS, "KRW-CD-NDS": CD_NDS})
nds_template = hlx.templates.get("KRW-CD-NDS")
assert ("projection", "KRW-CD-3M") in won.contents()
for tenor, quote in CD_NDS.items():
    calibration_instrument = nds_template.nds(MARKET_DATE, tenor, notional=KRW_NOTIONAL, fixed_rate=quote, side=hlx.products.Side.Receiver)
    print(f"{tenor:>3} NDS: quoted {quote:.4%}, par {calibration_instrument.par_rate(won):.6%}")
    assert abs(calibration_instrument.par_rate(won) - quote) < 1e-9

# --- 3. A 4Y NDS between the quotes -------------------------------------------
# Four years sits between the 3Y and 5Y calibration instruments, so its par rate does too. It
# reads the dollar discount curve (every payment is in dollars), the CD
# projection, and the offshore won curve (to carry won amounts to their
# fixing dates). The holder receives fixed by default; paying fixed is the
# mirror.
nds = nds_template.nds(MARKET_DATE, "4Y", notional=KRW_NOTIONAL, fixed_rate=0.0285, side=hlx.products.Side.Receiver)
payer = nds_template.nds(MARKET_DATE, "4Y", notional=KRW_NOTIONAL, fixed_rate=0.0285, side=hlx.products.Side.Payer)
needs = nds.market_data_needs()
par = nds.par_rate(won)
at_par = nds_template.nds(MARKET_DATE, "4Y", notional=KRW_NOTIONAL, fixed_rate=par, side=hlx.products.Side.Receiver)
print("4Y NDS reads:", needs)
print(f"4Y par {par:.6%}; receive 2.85%: {nds.npv(won):,.2f} USD; pay: {payer.npv(won):,.2f} USD")
assert needs == [("discount", "USD"), ("projection", "KRW-CD-3M"), ("foreign_discount", "KRW-CSA-USD")]
assert CD_NDS["3Y"] < par < CD_NDS["5Y"]
assert abs(at_par.npv(won)) < 1e-6
assert payer.npv(won) == -nds.npv(won)

# --- 4. Every won flow settles in dollars -------------------------------------
# Each coupon is struck in won and converted at the USD/KRW fixing two
# business days before it is paid. The table carries both dates and the
# settlement currency; the rows' present values, in dollars, sum to the value.
table = nds.cashflow_records(won)
print(table)
flows = table.to_dict()
assert set(flows["currency"]) == {"KRW"} and set(flows["settlement_currency"]) == {"USD"}
assert all(fixing < paid for fixing, paid in zip(flows["fx_fixing_date"], flows["payment_date"]))
assert abs(sum(flows["pv"]) - nds.npv(won)) < 1e-6

# --- 5. The rupee NDCCS -------------------------------------------------------
# Receive 6.40% on 1,321.5 million rupees against SOFR on 15 million dollars,
# two years. The agreed rate is dollars per rupee, 1/88.10. On this market
# rupee rates are higher, so the par rate is above 6.40% and receiving 6.40%
# is worth less than nothing. By leg, both legs value in dollars, and the
# rupee coupons and redemption settle in dollars at their fixings.
START, END, INR_NOTIONAL = dt.date(2026, 11, 4), dt.date(2028, 11, 4), 1_321.5e6
ndccs_template = hlx.templates.get("INR-USD-NDCCS")
ndccs = ndccs_template.cross_currency_swap(START, END, notional=INR_NOTIONAL, fx_rate=1 / 88.10, fixed_rate=0.0640)
fair_rate = ndccs.par_rate(market)
fair = ndccs_template.cross_currency_swap(START, END, notional=INR_NOTIONAL, fx_rate=1 / 88.10, fixed_rate=fair_rate)
rows = ndccs.leg_npvs(market).to_dict()
print(f"NDCCS at 6.40%: {ndccs.npv(market):,.2f} USD; par {fair_rate:.5%}; at par {fair.npv(market):,.6f}")
for side, ccy, local, npv in zip(rows["side"], rows["ccy"], rows["npv_local"], rows["npv"]):
    print(f"  {side:<8} {ccy}  local {local:>18,.2f}  in {rows['npv_ccy'][0]} {npv:>16,.2f}")
records = ndccs.cashflow_records(market).to_dict()
rupee = [(s, f, p) for c, s, f, p in zip(records["currency"], records["settlement_currency"], records["fx_fixing_date"], records["payment_date"]) if c == "INR"]
assert ndccs.npv(market) < 0.0 < fair_rate - 0.0640
assert abs(fair.npv(market)) < 1e-6
assert set(rows["npv_ccy"]) == {"USD"} and abs(sum(rows["npv"]) - ndccs.npv(market)) < 1e-6
assert rupee and all(s == "USD" and f < p for s, f, p in rupee)

# --- 6. A rate quoted the wrong way round -------------------------------------
# Rupees are quoted per dollar (88.10), but the NDCCS's agreed rate is dollars
# per rupee. Passing the market quote as it reads builds, and the valuation
# refuses it: it is more than ten times off the market's own rate while its
# reciprocal is close, so the error names the fix.
inverted = ndccs_template.cross_currency_swap(START, END, notional=INR_NOTIONAL, fx_rate=88.10, fixed_rate=0.0640)
try:
    inverted.npv(market)
except hlx.PricingError as refused:
    print("refused:", refused)
    assert "1/88.1" in str(refused)
else:
    raise AssertionError("an inverted agreed rate must be refused")
