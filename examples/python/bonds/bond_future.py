"""A Treasury note future at the 2 November 2026 close: factors, basket, CTD.

What it is
    A bond future is a forward on a basket: the short delivers any one of a
    list of notes at the end of the contract month and is paid the futures
    price times that note's conversion factor, plus its accrued. The factor
    puts notes with different coupons and maturities on one scale, but not a
    perfect one, so one note is always cheapest to deliver (CTD), and the
    future trades off that note's forward price.

Convention
    CME 10-year note contract: $100,000 face per contract, prices per 100.
    The CME conversion factor is the price of $1 of the note at a 6% yield,
    on its life from the first day of the delivery month, rounded down to whole
    quarters for the 10-year contract (to whole months for the 2-, 3- and
    5-year). Basis is quoted per 100: gross basis is the spot clean price less
    futures x factor, net basis the forward clean price less it. The implied
    repo is the financing rate that turns spot cash into the invoice at
    delivery, quoted on the money-market basis (ACT/360 in dollars). The
    position is margined daily, so its value is undiscounted.

What it shows
    1. CME conversion factors, against the exchange's own formula;
    2. the basket: gross basis, net basis, and the cheapest to deliver;
    3. the implied repo, rebuilt from the spot and the invoice;
    4. a futures position: worth the move from its traded price;
    5. Eurex and ICE gilt factors from their exchanges' formulas;
    6. the implied repo restated on another day count.

Limitations
    `BondFuturePosition` is partial: exchange calendars are not modelled (the
    delivery dates are stated, not derived), and the Euro-BTP and CONF (CHF)
    factor formulas have no published factor that pins them, so this example
    shows the CME, Eurex EUR and ICE gilt factors only.

Market
    `USD_SOFR_CLOSE` (made-up SOFR OIS par closes) from the shared `market`
    module. The three deliverable notes, the general-collateral repo rate, the
    futures quote, the Bund-style and gilt-style bonds are made-up data for
    illustration, not a market record; no real security is named.

Run (from examples/python)
    python -m bonds.bond_future
    cargo run -p helixio-examples --example bonds-bond_future
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: a March 2027 10-year
# note contract, three fictional deliverable notes paying semiannually on
# ACT/ACT ICMA, a flat 3.85% general-collateral repo rate and a 112.50 quote.
DELIVERY_MONTH = dt.date(2027, 3, 1)
DELIVERY = dt.date(2027, 3, 31)  # last delivery day, stated: no exchange calendar
NOTES = [  # (key, issue, maturity, coupon)
    ("A", dt.date(2023, 11, 15), dt.date(2033, 11, 15), 0.04125),
    ("B", dt.date(2024, 8, 15), dt.date(2034, 8, 15), 0.03625),
    ("C", dt.date(2025, 5, 15), dt.date(2035, 5, 15), 0.04375),
]
GC_REPO = 0.0385
QUOTED = 112.50
CONTRACTS, CONTRACT_SIZE = 25.0, 100_000.0
def read(row):
    """One deliverable's analysis row, as a dict of its readings."""
    return {
        "key": row.key(),
        "conversion_factor": row.conversion_factor(),
        "forward_clean": row.forward_clean(),
        "basis": row.basis(),
        "net_basis": row.net_basis(),
        "interim_coupons": row.interim_coupons(),
        "implied_repo": row.implied_repo(),
    }


def coupon_dates(maturity, after, until):
    """The semiannual coupon dates of a note in (after, until], stepped back from maturity."""
    dates, k = [], 0
    while True:
        months = maturity.year * 12 + maturity.month - 1 - 6 * k
        paid = dt.date(months // 12, months % 12 + 1, maturity.day)
        if paid <= after:
            return sorted(dates)
        if paid <= until:
            dates.append(paid)
        k += 1


TERMS = {key: (issue, maturity, coupon) for key, issue, maturity, coupon in NOTES}
notes = {
    key: hlx.products.fixed_rate_bond("USD", issue, maturity, coupon=coupon, frequency=hlx.dates.Frequency.SemiAnnual,
                                      day_count=hlx.dates.DayCountFraction.ActActIcma)
    for key, (issue, maturity, coupon) in TERMS.items()
}

# --- 1. CME conversion factors ------------------------------------------------
# The factor is what $1 of the note would be worth if every Treasury yielded
# 6%, measured from the first day of the delivery month with the remaining
# life rounded down to whole quarters. Below a 6% coupon a note prices under
# par at 6%, so its factor is below one. The exchange publishes the formula,
# so it is written out here and the library's factor must equal it.
factors = {}
for key, _, maturity, coupon in NOTES:
    factors[key] = hlx.products.cme_conversion_factor(coupon, maturity, DELIVERY_MONTH, rounding=hlx.products.CmeMaturityRounding.Quarter)
    months = (maturity.year - DELIVERY_MONTH.year) * 12 + maturity.month - DELIVERY_MONTH.month
    n, z = divmod(months - (maturity.day < DELIVERY_MONTH.day), 12)
    z -= z % 3  # quarter rounding
    v = z if z < 7 else z - 6
    a = 1.03 ** (-v / 6.0)
    b = coupon / 2.0 * (6.0 - v) / 6.0
    c = 1.03 ** -(2 * n if z < 7 else 2 * n + 1)
    d = coupon / 0.06 * (1.0 - c)
    by_formula = int((a * (coupon / 2.0 + c + d) - b) * 1e4 + 0.5) / 1e4
    month = hlx.products.cme_conversion_factor(coupon, maturity, DELIVERY_MONTH, rounding=hlx.products.CmeMaturityRounding.Month)
    print(f"note {key}  {coupon:.3%}  {maturity}  factor {factors[key]:.4f}  (month-rounded {month:.4f})")
    assert abs(factors[key] - by_formula) < 1e-12, "CME's published formula"
    assert 0.0 < factors[key] < 1.0, "a coupon under 6% prices under par at 6%"
    # Month rounding keeps more of the life; below 6% more life means a lower price.
    assert month <= factors[key]

# --- 2. The basket and the cheapest to deliver --------------------------------
# Each note is priced spot off the SOFR discount curve and carried to the
# delivery day on the general-collateral repo curve. Gross basis compares the
# spot price with the invoice; net basis compares the forward, so it strips
# out the carry (coupon income less financing). The short picks the note with
# the smallest net basis, which is the one whose financing rate implied by
# the futures price is the highest: buying it and delivering it earns the most.
# The future's fair price is that note's forward over its factor.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_repo_curve("USD", hlx.curves.DiscountCurve.flat(MARKET_DATE, GC_REPO))
)
future = hlx.products.bond_future(DELIVERY, [{"bond": notes[k], "conversion_factor": factors[k], "key": k} for k, *_ in NOTES])
analysis = hlx.bonds.future_analysis(future, market, QUOTED)
rows = [read(row) for row in analysis.rows()]
print("key  factor  gross basis  net basis  implied repo  coupons")
for row in rows:
    print(f"{row['key']}    {row['conversion_factor']:.4f}  {row['basis']:11.6f}  {row['net_basis']:9.6f}"
          f"  {row['implied_repo']:11.6%}  {row['interim_coupons']:.4f}")
summary = {"ctd": analysis.ctd(), "theoretical_price": analysis.theoretical_price()}
ctd = min(rows, key=lambda row: row["net_basis"])
theoretical = summary["theoretical_price"]
print(f"cheapest to deliver   {summary['ctd']}")
print(f"theoretical price     {theoretical:.6f} against {QUOTED:.2f} quoted")
for row in rows:
    note, factor = notes[row["key"]], row["conversion_factor"]
    spot = hlx.bonds.forward_price(note, market, MARKET_DATE, hlx.bonds.PriceBasis.Clean)
    forward = hlx.bonds.forward_price(note, market, DELIVERY, hlx.bonds.PriceBasis.Clean, "USD")
    assert abs(row["basis"] - (spot - QUOTED * factor)) < 1e-12, "spot against the invoice"
    assert abs(row["net_basis"] - (forward - QUOTED * factor)) < 1e-12, "forward against the invoice"
assert summary["ctd"] == ctd["key"], "the smallest net basis"
assert ctd["implied_repo"] == max(row["implied_repo"] for row in rows), "the highest implied repo"
assert abs(theoretical - ctd["forward_clean"] / ctd["conversion_factor"]) < 1e-12


# --- 3. The implied repo, rebuilt ---------------------------------------------
# Buy the note today for its dirty price, receive any coupon before delivery
# (reinvested to delivery at the same rate), deliver it for futures x factor
# plus accrued. The implied repo r solves
#     spot_dirty x (1 + r tau) = invoice + coupons + r x coupon carry,
# with tau the money-market year fraction to delivery. Comparing it with the
# repo rate the desk can actually finance at says whether the basis is rich.
def implied_repo(note, row, days_in_year):
    spot_dirty = hlx.bonds.forward_price(note, market, MARKET_DATE, hlx.bonds.PriceBasis.Dirty)
    invoice = QUOTED * row["conversion_factor"] + note.accrued(DELIVERY)
    tau = (DELIVERY - MARKET_DATE).days / days_in_year
    _, maturity, rate = TERMS[row["key"]]
    coupon = 100.0 * rate / 2.0
    paid = coupon_dates(maturity, MARKET_DATE, DELIVERY)
    coupons = coupon * len(paid)
    carry = sum(coupon * (DELIVERY - day).days / days_in_year for day in paid)
    assert abs(row["interim_coupons"] - coupons) < 1e-12, "the coupons paid before delivery"
    return (invoice + coupons - spot_dirty) / (spot_dirty * tau - carry)


for row in rows:
    rebuilt = implied_repo(notes[row["key"]], row, 360.0)
    print(f"note {row['key']}  implied repo {row['implied_repo']:.6%}  rebuilt {rebuilt:.6%}  GC {GC_REPO:.2%}")
    assert abs(row["implied_repo"] - rebuilt) < 1e-12

# --- 4. A futures position ---------------------------------------------------
# Twenty-five contracts bought at the quote. A future is margined every day,
# so nothing is discounted: the position is worth contracts x size/100 x
# (model price - traded price). One point is $1,000 per contract. Selling
# reverses it, and the value moves one for one against the traded price.
def booked(traded, position=hlx.products.Position.Long):
    return hlx.products.bond_future_position(
        future, contracts=CONTRACTS, contract_size=CONTRACT_SIZE, traded_price=traded, position=position
    )


long_value = booked(QUOTED).npv(market)
short_value = booked(QUOTED, position=hlx.products.Position.Short).npv(market)
print(f"25 long at {QUOTED:.2f}      {long_value:,.2f}")
print(f"25 short at {QUOTED:.2f}     {short_value:,.2f}")
assert abs(long_value - (theoretical - QUOTED) * CONTRACTS * CONTRACT_SIZE / 100.0) < 1e-6
assert abs(short_value + long_value) < 1e-6, "short is minus long"
higher = booked(QUOTED + 0.5).npv(market)
assert abs((long_value - higher) - 0.5 * CONTRACTS * 1_000.0) < 1e-6, "half a point is $500 a contract"

# --- 5. Eurex and ICE gilt factors -------------------------------------------
# Eurex prices an annual euro government bond at the contract's 6% notional
# coupon from the delivery day (the 10th of the month); ICE's Long Gilt
# factor is the gilt's clean price per unit nominal at a 4% gilt yield on the
# first day of the delivery month. Both are the bond's own price at the
# contract's notional yield, so a higher coupon on the same dates gives a
# higher factor, and the gilt's factor is its gilt-convention price / 100.
eurex_delivery = dt.date(2027, 3, 10)
bund_low = hlx.products.eurex_conversion_factor(
    0.0260, dt.date(2036, 2, 15), eurex_delivery,
    interest_start=dt.date(2026, 2, 15), first_coupon=dt.date(2027, 2, 15),
)
bund_high = hlx.products.eurex_conversion_factor(
    0.0310, dt.date(2036, 2, 15), eurex_delivery,
    interest_start=dt.date(2026, 2, 15), first_coupon=dt.date(2027, 2, 15),
)
gilt = hlx.products.fixed_rate_bond("GBP", dt.date(2024, 1, 22), dt.date(2045, 7, 22), coupon=0.0450,
                                    frequency=hlx.dates.Frequency.SemiAnnual, day_count=hlx.dates.DayCountFraction.ActActIcma)
ice = hlx.products.ice_gilt_conversion_factor(gilt, DELIVERY_MONTH)
at_four = gilt.price(0.04, DELIVERY_MONTH, hlx.bonds.PriceBasis.Clean, hlx.bonds.YieldConvention.UkGilt)
print(f"Eurex, 2.60% 2036        {bund_low:.6f}")
print(f"Eurex, 3.10% 2036        {bund_high:.6f}")
print(f"ICE, 4.50% 2045 gilt     {ice:.7f}  (clean at 4%: {at_four:.6f})")
assert bund_low < bund_high < 1.0, "a higher coupon, a higher factor; both under 6%"
assert abs(ice - at_four / 100.0) < 5e-8, "the gilt's clean price at 4%, rounded to 7dp"
assert ice > 1.0, "a coupon above the 4% notional prices above par"

# --- 6. The implied repo on another day count ---------------------------------
# The implied repo is quoted on the currency's money-market basis unless the
# contract says otherwise. Restated on ACT/365 Fixed it is the same trade with
# a longer year, so the rate is higher; the rebuild of step 3 on a 365-day
# year gives it exactly.
on_365 = hlx.bonds.future_analysis(
    hlx.products.bond_future(DELIVERY, [{"bond": notes[k], "conversion_factor": factors[k], "key": k} for k, *_ in NOTES], repo_day_count=hlx.dates.DayCountFraction.Act365Fixed),
    market,
    QUOTED,
)
for row, other in zip(rows, on_365.rows()):
    restated = read(other)
    print(f"note {row['key']}  ACT/360 {row['implied_repo']:.6%}  ACT/365F {restated['implied_repo']:.6%}")
    assert abs(restated["implied_repo"] - implied_repo(notes[row["key"]], restated, 365.0)) < 1e-12
    assert (restated["implied_repo"] > row["implied_repo"]) == (row["implied_repo"] > 0.0)
