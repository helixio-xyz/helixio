"""USD, EUR and GBP rates conventions side by side, in six steps.

What it is
    Before a rates trade has a price it has conventions: which overnight or
    term rate it references, how days are counted, how many business days
    after the trade it starts, on which holiday calendar, how often each leg
    pays. They differ by currency, and getting one wrong moves real money.
    This example reads them from the registries every product books through,
    so what it prints is what the library applies, never a copy of it.

Convention
    The three benchmark overnight rates: SOFR (USD, New York Fed), €STR (EUR,
    ECB) and SONIA (GBP, Bank of England). USD and EUR count Act/360 and
    start two business days after the trade (T+2); GBP counts Act/365 Fixed
    and starts the same day (T+0). OIS pay annually on both legs. EURIBOR
    survives as a term rate (fixing two TARGET days before its period);
    USD term SOFR is quoted on a 3M tenor; GBP has no term benchmark left.

What it shows
    1. the overnight benchmarks: day count, publication lag, calendar;
    2. the term benchmarks: tenor, fixing lag, end-of-month rule;
    3. spot: the start date each currency's swaps take from the close;
    4. the OIS conventions side by side, read from the booking builder;
    5. the day count is money: one year at 3% pays N x 3% x days/360 or /365;
    6. the rates templates each currency trades.

Market
    `MARKET_DATE`, `USD_SOFR_CLOSE`, `EUR_CLOSE` and `GBP_CLOSE` (made-up par
    closes) from the shared `market` module. The trade terms are made up for
    illustration; the conventions are the registry's.

Run (from examples/python)
    python -m rates.conventions
    cargo run -p helixio-examples --example rates-conventions
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, GBP_CLOSE, MARKET_DATE, USD_SOFR_CLOSE

CURRENCIES = ("USD", "EUR", "GBP")
OIS = {"USD": "USD-SOFR-OIS", "EUR": "EUR-ESTR-OIS", "GBP": "GBP-SONIA-OIS"}
BENCHMARK = {"USD": "USD-SOFR", "EUR": "EUR-ESTR", "GBP": "GBP-SONIA"}
CLOSES = {"USD": USD_SOFR_CLOSE, "EUR": EUR_CLOSE, "GBP": GBP_CLOSE}

# --- 1. The overnight benchmarks ----------------------------------------------
# Each currency's risk-free rate is an overnight rate published by its central
# bank. The day count turns a rate into interest; the publication lag is how
# many business days after the day it covers a print appears; the calendar is
# whose holidays skip a print. USD and EUR count Act/360, sterling Act/365F.
print("| Code | Name | Currency | Day count | Publication lag | Calendar |")
for kind, _, code in hlx.Index.codes():
    index = hlx.Index(code)
    if kind == hlx.IndexKind.Overnight and index.currency() in CURRENCIES:
        print(
            f"| {code} | {index.name()} | {index.currency()} | {index.day_count()} | "
            f"{index.fixing_lag_days()}d | {index.fixing_calendar().name()} |"
        )
assert hlx.Index("USD-SOFR").day_count() == hlx.Index("EUR-ESTR").day_count() == hlx.dates.DayCountFraction.Act360
assert hlx.Index("GBP-SONIA").day_count() == hlx.dates.DayCountFraction.Act365Fixed

# --- 2. The term benchmarks ---------------------------------------------------
# A term rate is fixed in advance for a whole period: EURIBOR (1M, 3M, 6M)
# fixes two TARGET days before the period starts; term SOFR is set on a 3M
# tenor. End-of-month means a period starting on a month's last business day
# ends on one too. Sterling LIBOR is gone, so GBP lists none.
term = [code for kind, _, code in hlx.Index.codes() if kind == hlx.IndexKind.Ibor and hlx.Index(code).currency() in CURRENCIES]
print("| Code | Tenor | Day count | Fixing lag | Roll | End of month | Calendar |")
for code in term:
    index = hlx.Index(code)
    print(
        f"| {code} | {index.tenor()} | {index.day_count()} | {index.fixing_lag_days()}d | "
        f"{index.business_day_convention()} | {'yes' if index.end_of_month() else 'no'} | "
        f"{index.fixing_calendar().name()} |"
    )
assert all(hlx.Index(code).fixing_lag_days() == 2 for code in term), "term rates fix T-2"
assert not any(hlx.Index(code).currency() == "GBP" for code in term)

# --- 3. Spot ----------------------------------------------------------------------
# A swap traded at the close starts on its spot date: the trade date plus the
# template's spot lag in business days on its calendar. USD and EUR are T+2,
# so Monday 2 November's trades start Wednesday the 4th; GBP is T+0.
for ccy in CURRENCIES:
    template = hlx.templates.get(OIS[ccy])
    print(f"{OIS[ccy]}: spot lag {template.spot_lag()}, spot date {template.spot_date(MARKET_DATE)}")
assert hlx.templates.get("USD-SOFR-OIS").spot_date(MARKET_DATE) == dt.date(2026, 11, 4)
assert hlx.templates.get("EUR-ESTR-OIS").spot_date(MARKET_DATE) == dt.date(2026, 11, 4)
assert hlx.templates.get("GBP-SONIA-OIS").spot_date(MARKET_DATE) == MARKET_DATE

# --- 4. OIS conventions side by side --------------------------------------------
# What a five-year OIS on each template would carry, read from the builder a
# swap is booked through before anything is booked. Both legs pay annually; a
# USD and a EUR OIS pay two and one business days after each period ends (the
# lag that lets the last print be published), a GBP OIS on the period end.
START, END = dt.date(2026, 11, 4), dt.date(2031, 11, 4)
FIELDS = ("index", "fixed_frequency", "fixed_day_count", "float_day_count", "calendar", "payment_lag")
print("| Template | " + " | ".join(FIELDS) + " |")
conventions = {}
for ccy in CURRENCIES:
    table = hlx.templates.swap_conventions(START, END, template=OIS[ccy]).to_dict()
    conventions[ccy] = dict(zip(table["field"], table["value"]))
    print(f"| {OIS[ccy]} | " + " | ".join(conventions[ccy][f] for f in FIELDS) + " |")
for ccy in CURRENCIES:
    fields = conventions[ccy]
    assert fields["index"] == BENCHMARK[ccy], "an OIS references its currency's benchmark"
    assert fields["fixed_day_count"] == str(hlx.Index(BENCHMARK[ccy]).day_count()), "fixed leg counts as the index"
    assert fields["fixed_frequency"] == "1Y"

# --- 5. The day count is money ----------------------------------------------------
# Book a one-year OIS receiving 3% on 10 million in each currency and read its
# fixed coupon. It pays N x 3% x year fraction, and the year fraction is the
# period's days over 360 for USD and EUR, over 365 for GBP: on 365 days the
# dollar and euro coupons are 365/360 of the sterling one.
coupons = {}
for ccy in CURRENCIES:
    market = hlx.MarketContext(MARKET_DATE).with_recipe_quotes(ccy, CLOSES[ccy])
    swap = (
        hlx.templates.get(OIS[ccy]).swap(MARKET_DATE).with_maturity("1Y")
        .with_notional(10e6).with_fixed_rate(0.03).build()
    )
    rows = swap.cashflow_records(market).to_dict()
    i = rows["kind"].index("Fixed")
    days = (rows["accrual_end"][i] - rows["accrual_start"][i]).days
    basis = 365.0 if ccy == "GBP" else 360.0
    coupons[ccy] = rows["amount"][i]
    print(f"{ccy}: {days} days on {conventions[ccy]['fixed_day_count']} pays {coupons[ccy]:,.2f}")
    assert abs(rows["year_fraction"][i] - days / basis) < 1e-12
    assert abs(coupons[ccy] - 10e6 * 0.03 * days / basis) < 1e-6
assert coupons["USD"] > coupons["GBP"], "Act/360 pays more than Act/365F on the same days"

# --- 6. The templates each currency trades ----------------------------------------
# Every rates product is booked from a registered template, which carries the
# conventions above. The catalogue lists them; pick one by code to book it.
catalogue = hlx.templates.catalogue().to_dict()
families = {ccy: [] for ccy in CURRENCIES}
for code, family in zip(catalogue["code"], catalogue["family"]):
    ccy = code.split("-")[0]  # a template code opens with its currency
    if ccy in families:
        families[ccy].append(family)
for ccy in CURRENCIES:
    print(f"{ccy}: {', '.join(sorted(set(families[ccy])))}")
assert all("OIS" in families[ccy] and "swaption" in families[ccy] for ccy in CURRENCIES)
