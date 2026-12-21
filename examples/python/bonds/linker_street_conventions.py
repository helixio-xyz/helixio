"""Street quoting conventions for inflation-linked bonds, UK, Australia and Brazil, in 5 steps.

What it is
    Every linker market pays a real coupon on indexed principal, but each one
    turns a real yield into a settlement price by its own published rule. A UK
    index-linked gilt quotes a money price, an Australian capital-indexed bond a
    price per 100 face that carries the indexation factor Kt, and a Brazilian
    NTN-B a unit price (PU) in reais: a quotation times the updated nominal
    value (VNA). These are quote conventions, not valuations: no discount
    curve enters any of them.

Convention
    UK (DMO): old gilts read RPI eight months back, flat within the month, and
    price with an assumed 3% future inflation, so the screen shows a money
    yield; new gilts read three months back, interpolated daily, and settle at
    the real price times the index ratio. Yields compound semiannually.
    Australia (AOFM): quarterly coupons, quarterly compounding, the index two
    quarters back; the price is rounded to three decimals. Brazil (ANBIMA): the
    yield compounds annually over business days / 252, the half-year coupon is
    the geometric half of the annual rate, the quotation is truncated to four
    decimals and the PU to six.

What it shows
    1. which index level each market reads at settlement;
    2. a UK gilt: money yield, money price and accrued, and the yield back;
    3. an Australian bond: Kt, the price from a real yield, and back;
    4. a Brazilian NTN-B: the VNA, the price on business/252, and back;
    5. one real yield, three prices: what each convention changes.

Limitations
    The rounding makes the Australian and Brazilian prices step functions of
    the yield, so a yield solved from a price lands on the step and the round
    trip is exact on the price, not on the yield. Kt here is the ratio form
    read from the index curve; a desk passes the published factor instead.

Market
    Only the valuation date comes from the shared `market` module. The three
    bonds, the UK-RPI, AU-CPI and BR-IPCA index levels and the flat discount
    curves are made-up data for illustration, not a market record.

Run (from examples/python)
    python -m bonds.linker_street_conventions
    cargo run -p helixio-examples --example bonds-linker_street_conventions
"""

import datetime as dt
import math

import helixio as hlx
from market import MARKET_DATE

# Made-up data for illustration, not a market record: synthetic index levels.
# Each list is the prints up to the close, then one far projected level. RPI is
# monthly, the Australian CPI quarterly (keyed on the quarter's last month) and
# IPCA is keyed on the 15th, the day the VNA steps to a new print.
LEVELS = {
    "UK-RPI": [(dt.date(2026, m, 1), 400.0 + 1.2 * m) for m in range(1, 10)] + [(dt.date(2036, 9, 1), 560.0)],
    "AU-CPI": [(dt.date(2025, 12, 1), 141.0), (dt.date(2026, 3, 1), 142.1), (dt.date(2026, 6, 1), 143.0),
               (dt.date(2026, 9, 1), 144.2), (dt.date(2036, 9, 1), 190.0)],
    "BR-IPCA": [(dt.date(2026, 9, 15), 7300.0), (dt.date(2026, 10, 15), 7330.0), (dt.date(2026, 11, 15), 7362.0),
                (dt.date(2036, 11, 15), 12000.0)],
}
# Made-up data for illustration, not a market record: four fictional bonds
# with one real coupon and one set of dates, so only the convention differs.
ISSUE, MATURITY, REAL_COUPON = dt.date(2024, 8, 15), dt.date(2034, 8, 15), 0.03
REAL_YIELD = 0.02
BASE = {"old gilt": 385.0, "new gilt": 392.0, "aud": 137.0, "ntnb": 1600.0}


def linker(currency, index, name, lag_months, frequency):
    return hlx.products.inflation_linked_bond(
        currency, index, base_index=BASE[name], real_coupon=REAL_COUPON, lag_months=lag_months, frequency=frequency,
        day_count=hlx.dates.DayCountFraction.ActActIcma, face=100.0, issue=ISSUE, maturity=MATURITY,
    )


old_gilt = linker("GBP", "UK-RPI", "old gilt", 8, hlx.dates.Frequency.SemiAnnual)
new_gilt = linker("GBP", "UK-RPI", "new gilt", 3, hlx.dates.Frequency.SemiAnnual)
aud = linker("AUD", "AU-CPI", "aud", 6, hlx.dates.Frequency.Quarterly)
ntnb = linker("BRL", "BR-IPCA", "ntnb", 0, hlx.dates.Frequency.SemiAnnual)
print(f"product              {ntnb.product()}")

# A street quote reads the index only; a flat 4% curve per currency is there
# because the market must be able to resolve everything the bond declares.
market = hlx.MarketContext(MARKET_DATE)
curves = {}
for (index, levels), currency in zip(LEVELS.items(), ("GBP", "AUD", "BRL")):
    curves[index] = hlx.curves.InflationCurve(MARKET_DATE, levels)
    flat_curve = hlx.curves.DiscountCurve.flat(MARKET_DATE, 0.04)
    market = market.with_discount(currency, flat_curve).with_inflation_curve(index, curves[index])
prints = [(index, at, level) for index, levels in LEVELS.items() for at, level in levels if at <= MARKET_DATE]
market = market.with_fixings(prints)
rpi = dict(LEVELS["UK-RPI"])

# --- 1. Which index level each market reads --------------------------------
# Settling on 2 November, an old gilt reads March RPI, eight months back and
# flat all month. A new gilt reads three months back and moves daily from the
# August print towards September's. The Australian bond reads six months back,
# and the NTN-B reads IPCA as of the settlement day itself, with no lag.
flat = hlx.linker.reference_index(old_gilt, market, hlx.linker.MonthObservation.Flat, MARKET_DATE)
daily = hlx.linker.reference_index(new_gilt, market, hlx.linker.MonthObservation.DailyInterpolated, MARKET_DATE)
aug, sep = rpi[dt.date(2026, 8, 1)], rpi[dt.date(2026, 9, 1)]
cpi_read = curves["AU-CPI"].index_level(dt.date(2026, 5, 2))
ipca_read = curves["BR-IPCA"].index_level(MARKET_DATE)
print(f"RPI flat 8m {flat:.4f}, RPI daily 3m {daily:.4f}, CPI 6m {cpi_read:.4f}, IPCA today {ipca_read:.4f}")
assert flat == rpi[dt.date(2026, 3, 1)]
assert abs(daily - (aug + (sep - aug) * (MARKET_DATE.day - 1) / 30)) < 1e-12
assert hlx.linker.reference_index(old_gilt, market, hlx.linker.MonthObservation.Flat, dt.date(2026, 11, 30)) == flat, "flat all month"

# --- 2. A UK gilt: money yield and money price ------------------------------
# The DMO turns a real yield into a money yield by assuming 3% inflation:
# (1 + money/2) = (1 + real/2) x 1.03^0.5. The old gilt's money price projects
# its unknown dividends at that rate; the new gilt needs no assumption, its
# money price is the real dirty price times the rounded index ratio. Either
# price gives the real yield back.
money_yield = hlx.linker.uk_money_yield_from_real_yield(REAL_YIELD)
print(f"real {REAL_YIELD:.4%} is money {money_yield:.6%}")
assert abs((1 + money_yield / 2) - (1 + REAL_YIELD / 2) * 1.03**0.5) < 1e-15
assert abs(hlx.linker.uk_real_yield_from_money_yield(money_yield) - REAL_YIELD) < 1e-15
for name, gilt in (("old gilt", old_gilt), ("new gilt", new_gilt)):
    money = hlx.linker.uk_money_dirty_price_from_real_yield(gilt, market, REAL_YIELD, MARKET_DATE)
    accrued = hlx.linker.uk_money_accrued(gilt, market, MARKET_DATE)
    back = hlx.linker.uk_real_yield_from_money_dirty_price(gilt, market, money, MARKET_DATE)
    print(f"{name}: money dirty {money:.6f}, accrued {accrued:.6f}, yield back {back:.6%}")
    assert abs(back - REAL_YIELD) < 1e-9 and 0.0 < accrued < money
uk_ratio = hlx.linker.street_index_ratio(new_gilt, market, hlx.linker.LinkerConvention.UkDmo, MARKET_DATE)
uk_real = hlx.linker.real_price_from_real_yield(new_gilt, hlx.linker.LinkerConvention.UkDmo, REAL_YIELD, MARKET_DATE, hlx.bonds.PriceBasis.Dirty)
assert abs(uk_ratio - round(round(daily, 5) / BASE["new gilt"], 5)) < 1e-12
assert abs(money - uk_real * uk_ratio) < 1e-12, "new gilt: real dirty times the ratio"

# --- 3. An Australian capital-indexed bond ----------------------------------
# Kt is the indexed capital per 100 face, to two decimals. p is half the CPI
# growth over the two quarters that end two quarters before the next coupon,
# the rate Kt steps by. With i = yield/4, v = 1/(1+i), n coupons after the
# next and f of d days left in the quarter, the AOFM price is
# v^(f/d) x (g(1 + a_n) + 100 v^n) x Kt (1 + p/100)^(-f/d) / 100, to 3 decimals.
next_coupon = dt.date(2026, 11, 15)
kt = hlx.linker.australian_indexation_factor(aud, market, MARKET_DATE)
p = hlx.linker.australian_coupon_factor(aud, market, next_coupon)
au_price = hlx.linker.australian_price_from_real_yield(aud, market, REAL_YIELD, MARKET_DATE)
au_back = hlx.linker.australian_real_yield_from_price(aud, market, au_price, MARKET_DATE)
print(f"Kt {kt:.2f}, p {p:.2f}, price {au_price:.3f}, yield back {au_back:.4%}")
cpi = dict(LEVELS["AU-CPI"])
assert kt == round(100 * cpi_read / BASE["aud"], 2)
assert abs(p - round(50 * (cpi[dt.date(2026, 6, 1)] / cpi[dt.date(2025, 12, 1)] - 1), 2)) < 1e-12
i, n, g = REAL_YIELD / 4, 31, 100 * REAL_COUPON / 4
v, left = 1 / (1 + i), (next_coupon - MARKET_DATE).days / (next_coupon - dt.date(2026, 8, 15)).days
au_capital = kt * (1 + p / 100) ** -left
by_hand = v**left * (g * (1 + (1 - v**n) / i) + 100 * v**n) * au_capital / 100
assert abs(au_price - round(by_hand, 3)) < 1e-9
assert hlx.linker.australian_price_from_real_yield(aud, market, au_back, MARKET_DATE, kt) == au_price

# --- 4. A Brazilian NTN-B ------------------------------------------------------
# The VNA is 1000 at the base date grown by IPCA, truncated to six decimals.
# Each flow (the geometric half-year coupon, plus 100 at maturity) is
# discounted at (1 + yield)^(du/252), du the Sao Paulo business days from
# settlement to payment. Their sum, truncated to four decimals, is the
# quotation; the PU is VNA x quotation / 100, truncated to six. 2 November is
# a holiday in Brazil, so du counts from the next business day.
sao_paulo = hlx.Calendar("BRSP")
vna = hlx.linker.anbima_nominal_value(ntnb, market, MARKET_DATE)
quote = hlx.linker.anbima_price_from_real_yield(ntnb, market, REAL_YIELD, MARKET_DATE, sao_paulo)
first_date, first_du, first_pv = quote.parcels[0]
print(f"VNA {vna:.6f}, quotation {quote.cotacao:.4f}, PU {quote.unit_price:.6f}")
print(f"{len(quote.parcels)} parcels, the first on {first_date} after {first_du} business days: {first_pv:.10f}")
coupon = round((1.03**0.5 - 1) * 100, 6)
summed = sum(pv for _, _, pv in quote.parcels)
assert not sao_paulo.is_business_day(MARKET_DATE)
assert first_du == sao_paulo.business_days_between(MARKET_DATE, first_date)
assert abs(vna - math.floor(1000 * ipca_read / BASE["ntnb"] * 1e6) / 1e6) < 1e-9
assert abs(first_pv - coupon / (1 + REAL_YIELD) ** (first_du / 252)) < 1e-9
assert abs(quote.cotacao - math.floor(summed * 1e4) / 1e4) < 1e-9
assert abs(quote.unit_price - math.floor(vna * quote.cotacao / 100 * 1e6) / 1e6) < 1e-6
br_back = hlx.linker.anbima_real_yield_from_price(ntnb, market, quote.unit_price, MARKET_DATE, sao_paulo, vna)
print(f"yield back {br_back:.4%}")
assert hlx.linker.anbima_price_from_real_yield(ntnb, market, br_back, MARKET_DATE, sao_paulo, vna).unit_price == quote.unit_price

# --- 5. One real yield, three prices -----------------------------------------
# Strip the indexation and the three markets still disagree about what a 3%
# coupon at a 2% real yield costs. The 2% compounds twice a year in London,
# four times in Sydney and once in Sao Paulo; the Brazilian coupon is the
# geometric half, not half; and Brazil counts business days where the others
# count calendar days. A real yield only compares within its own convention.
au_real = 100 * au_price / au_capital
annual = [(1 + REAL_YIELD / k) ** k - 1 for k in (2, 4, 1)]
print(f"per 100 indexed at {REAL_YIELD:.2%}: UK {uk_real:.4f}, Australia {au_real:.4f}, Brazil {quote.cotacao:.4f}")
print(f"annual equivalents: UK {annual[0]:.4%}, Australia {annual[1]:.4%}, Brazil {annual[2]:.4%}")
assert min(abs(uk_real - au_real), abs(au_real - quote.cotacao), abs(uk_real - quote.cotacao)) > 0.01
assert annual[1] > annual[0] > annual[2], "the same quoted yield, three effective yields"
