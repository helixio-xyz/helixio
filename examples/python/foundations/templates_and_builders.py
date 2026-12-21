"""Templates and builders: from a registry code to a booked trade, in seven steps.

What it is
    A template is one market's standing agreement about one instrument: the
    calendar, the spot lag, the payment lag, the day counts, the frequencies,
    the index. A desk never restates them per trade; it names the template by
    its registry code and states only what the trade itself decides. This
    example walks the registry, opens a builder on the USD SOFR OIS template,
    drafts trades, strikes one at par, derives a custom template, and books
    against counterparties whose collateral agreements pick the discount curve.

Convention
    USD SOFR OIS: spot is two New York business days after the trade date,
    both legs pay annually with a two-business-day payment lag, both accrue
    Act/360 (the index's own day count), and dates roll Modified Following on
    the SOFR calendar. A trade's collateral decides its discounting: cash
    posted in USD under a USD CSA earns SOFR, so the trade discounts on the
    SOFR curve; cash posted in EUR discounts USD flows on the USD-under-EUR
    curve, which the cross-currency market (FX swaps and basis) pins.

What it shows
    1. the registry files every template under a unique code, by family;
    2. a template's conventions read as a table before anything is booked;
    3. a draft starts at the template's spot and runs the stated tenor;
    4. a trade struck at par is worth nothing, and payer = -receiver;
    5. a draft that lacks its rate, or a code nobody registered, is refused;
    6. a custom template overrides one convention and leaves the registered one;
    7. a counterparty's CSA chooses the discount curve.

Market
    `USD_SOFR_CLOSE`, `EUR_CLOSE`, `FX_SPOTS` and `PARTIES` from the shared
    `market` module. The USD-under-EUR cross sheet in step 7 is made-up data
    for illustration, not a market record.

Run (from examples/python)
    python -m foundations.templates_and_builders
    cargo run -p helixio-examples --example foundations-templates_and_builders
"""

from collections import Counter

import helixio as hlx
from market import EUR_CLOSE, FX_SPOTS, MARKET_DATE, PARTIES, USD_SOFR_CLOSE

#: Made-up data for illustration, not a market record: the cross-currency
#: sheet the EUR/USD collateral curve solves from. FX swaps are quoted as
#: outright forwards in USD per EUR (spot is 1.1437; USD rates sit above EUR
#: rates, so a euro buys more dollars forward), and the €STR/SOFR basis swaps
#: as the spread on the EUR leg.
CROSS = {
    "EUR-USD-FXSWAP": {"3M": 1.1478, "6M": 1.1519, "1Y": 1.1600},
    "EUR-USD-ESTR-SOFR-BASIS": {"2Y": -0.0011, "5Y": -0.0013, "10Y": -0.0012},
}

market = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_CLOSE)

# --- 1. The template registry --------------------------------------------------
# Every product the library books through a template is filed under a code: a
# currency, an index and a product, "USD-SOFR-OIS". The registry is reference
# data, so it is the same on every date and on every desk; a trade booked on a
# code carries every convention that code stands for. Codes are unique, and a
# code resolves to the family the listing reports.
listing = hlx.templates.catalogue().to_dict()
families = Counter(listing["family"])
print(f"{len(listing['code'])} templates in {len(families)} families")
for family, count in sorted(families.items()):
    print(f"  {family:<22} {count}")
assert len(set(listing["code"])) == len(listing["code"]), "every code is unique"
for code in ("USD-SOFR-OIS", "EUR-EURIBOR-3M-IRS", "USD-SOFR-3M-FUT", "USD-EUR-FXSWAP"):
    listed = listing["family"][listing["code"].index(code)]
    assert hlx.templates.get(code).family() == hlx.templates.TemplateFamily.parse(listed), f"{code} resolves to its listed family"

# --- 2. What a template carries ------------------------------------------------
# Before anything is booked, the template states its conventions: the same
# builder that books the swap reads them back as a table. Spot is the first
# accrual day: two New York business days after the trade date, so a Monday
# trade starts on Wednesday. An overnight swap's two legs accrue on the
# index's own day count, so the fixed and the floating legs agree on Act/360,
# and both pay two business days after each period ends, which gives the
# floating leg time to compound the last print of the period.
sofr = hlx.templates.get("USD-SOFR-OIS")
spot = sofr.spot_date(MARKET_DATE)
five_years = hlx.dates.add_period(spot, "5Y")
table = hlx.templates.swap_conventions(spot, five_years, template="USD-SOFR-OIS").to_dict()
terms = dict(zip(table["field"], table["value"]))
for field, value in terms.items():
    print(f"  {field:<24} {value}")
print(f"trade date {MARKET_DATE} -> spot {spot}")
assert spot > MARKET_DATE and spot.weekday() < 5, "spot is a later business day"
assert terms["fixed_day_count"] == terms["float_day_count"], "one day count on both legs"
assert terms["index"] == "USD-SOFR"

# --- 3. A draft from the template ----------------------------------------------
# `swap(trade_date)` opens a draft that already holds every convention; each
# `with_*` states one term the trade decides. A spot-starting "5Y" runs from
# spot for five years; a forward tenor "1Y4Y" starts one year after spot and
# runs four, so it ends with the 5Y; a stated termination date ends the swap
# on that date instead. A swap's side is the fixed leg's: a payer pays fixed.
draft = sofr.swap(MARKET_DATE).with_notional(60e6).with_side(hlx.products.Side.Payer)
five = dict(draft.with_maturity("5Y").with_fixed_rate(0.0381).build().contract_dates())
forward = dict(draft.with_maturity("1Y4Y").with_fixed_rate(0.0381).build().contract_dates())
dated = dict(draft.with_termination(five["termination"]).with_fixed_rate(0.0381).build().contract_dates())
print(f"5Y    {five['effective']} to {five['termination']}")
print(f"1Y4Y  {forward['effective']} to {forward['termination']}")
print(f"dated {dated['effective']} to {dated['termination']}")
assert five["effective"] == spot
assert forward["effective"] == hlx.dates.add_period(spot, "1Y")
assert forward["termination"] == five["termination"] == dated["termination"]

# --- 4. Strike at par ----------------------------------------------------------
# The one term the market decides is the fixed rate. `at_par` strikes it so the
# swap is worth nothing on the market it is struck on. The 5Y is on the sheet,
# so the swap struck at par is exactly a curve calibration instrument, and its rate is the
# quote. A receiver at the same rate is the payer's mirror: the two values sum
# to zero on any market.
payer = draft.with_maturity("5Y").at_par(market)
par = payer.par_rate(market)
receiver = sofr.swap(MARKET_DATE).with_maturity("5Y").with_notional(60e6).with_side(hlx.products.Side.Receiver).with_fixed_rate(par).build()
print(f"5Y payer struck at {par:.5%}, worth {abs(payer.npv(market)):.2f}")
assert abs(payer.npv(market)) < 1e-6
assert abs(par - USD_SOFR_CLOSE["USD-SOFR-OIS"]["5Y"]) < 1e-10, "par on a quoted tenor is the quote"
off = draft.with_maturity("5Y").with_fixed_rate(par + 0.0010).build()
mirror = sofr.swap(MARKET_DATE).with_maturity("5Y").with_notional(60e6).with_side(hlx.products.Side.Receiver).with_fixed_rate(par + 0.0010).build()
print(f"10bp over par: payer {off.npv(market):,.2f}, receiver {mirror.npv(market):,.2f}")
assert off.npv(market) < 0.0, "paying above par costs the payer"
assert abs(off.npv(market) + mirror.npv(market)) < 1e-6, "payer = -receiver"
assert abs(receiver.npv(market)) < 1e-6

# --- 5. What a builder refuses -------------------------------------------------
# A draft with no rate and no market to strike it on refuses rather than guess
# a rate, and says how to state one. A code the registry does not hold is
# refused by name, and the refusal lists the codes that do resolve, so a
# mistyped code fails where it is written.
try:
    sofr.swap(MARKET_DATE).with_maturity("5Y").build()
except ValueError as refused:
    print("no rate:", str(refused)[:90], "...")
    assert "at_par" in str(refused)
else:
    raise AssertionError("a draft with no rate must refuse")
try:
    hlx.templates.get("USD-SOFR-OISS")
except ValueError as refused:
    print("unknown code:", str(refused)[:70], "...")
    assert "USD-SOFR-OISS" in str(refused) and "USD-SOFR-OIS," in str(refused)
else:
    raise AssertionError("an unknown code must be refused")

# --- 6. A custom template ------------------------------------------------------
# Templates are frozen: overriding a convention returns a new template and the
# registered one is unchanged. A bilateral trade that pays on the accrual end
# itself (no payment lag) is the registered SOFR OIS with one term changed:
# its last coupon pays on its accrual end, while the registered template pays
# two business days later. Everything else, dates and accruals, is the same.
same_day = sofr.with_payment_lag(0)
lagged = draft.with_maturity("5Y").with_fixed_rate(0.0381).build()
unlagged = same_day.swap(MARKET_DATE).with_maturity("5Y").with_notional(60e6).with_side(hlx.products.Side.Payer).with_fixed_rate(0.0381).build()
last_lagged, last_unlagged = lagged.legs()[0].coupons()[-1], unlagged.legs()[0].coupons()[-1]
print(f"registered pays {lagged.final_payment_date()}, lag 0 pays {unlagged.final_payment_date()}")
assert unlagged.final_payment_date() == last_unlagged.accrual_end() == last_lagged.accrual_end()
assert lagged.final_payment_date() > last_lagged.accrual_end()
again = sofr.swap(MARKET_DATE).with_maturity("5Y").with_fixed_rate(0.0381).build()
assert again.final_payment_date() == lagged.final_payment_date(), "the registered template is untouched"

# --- 7. Counterparties and their CSA -------------------------------------------
# A counterparty is an acronym and a credit support annex, named by the
# overnight index its collateral earns. Facing a party that posts EUR, a USD
# swap discounts on the USD-under-EUR curve: the dollar value of cash funded
# in euros, read from FX swaps and the €STR/SOFR basis. Facing a party that
# posts USD, it discounts on the plain SOFR curve, which is what a trade with
# no counterparty already does. A market can carry the counterparty master,
# so a desk books by acronym; an acronym it does not hold is absent.
euro_csa = hlx.Counterparty(PARTIES[1], "EUR-ESTR")
dollar_csa = hlx.Counterparty("Example Pension Fund", "USD-SOFR")
print(f"{PARTIES[1]} posts {euro_csa.collateral_currency()}: USD discounts on {euro_csa.collateral_for('USD')}")
print(f"Example Pension Fund posts {dollar_csa.collateral_currency()}: USD discounts on {dollar_csa.collateral_for('USD')}")
cross = (
    market.with_recipe_quotes("EUR", EUR_CLOSE)
    .with_fx_rates(FX_SPOTS)
    .with_recipe_quotes("USD-CSA-EUR", CROSS)
    .with_counterparties([euro_csa, dollar_csa])
)
quoted = sofr.swap(MARKET_DATE).with_maturity("5Y").with_notional(60e6).with_fixed_rate(0.0400)
facing_eur = quoted.with_counterparty(euro_csa).build().npv(cross)
facing_usd = quoted.with_counterparty(dollar_csa).build().npv(cross)
house = quoted.build().npv(cross)
print(f"receive 4% for 5Y: under EUR CSA {facing_eur:,.2f}, under USD CSA {facing_usd:,.2f}, none {house:,.2f}")
assert euro_csa.collateral_for("USD") == "USD-CSA-EUR" and dollar_csa.collateral_for("USD") == "USD"
assert facing_usd == house, "a USD CSA is the default discounting"
assert facing_eur != house, "a EUR CSA reads the cross curve"
assert cross.try_counterparty("Nobody") is None
fair = quoted.with_counterparty(cross.counterparty(PARTIES[1])).at_par(cross)
print(f"par facing {PARTIES[1]}: {fair.par_rate(cross):.5%}")
assert abs(fair.npv(cross)) < 1e-6, "par under the CSA's own discounting is worth nothing"
