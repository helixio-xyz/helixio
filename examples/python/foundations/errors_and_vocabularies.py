"""Closed vocabularies, refused inputs, and the error each layer raises.

What it is
    How the library says "no". Every convention a desk names (a frequency, a
    day count, a business-day rule, a risk measure) belongs to a closed set:
    a spelling parses to a member or is refused on the spot with the list of
    what the set accepts. Past parsing, every refusal has a class, and the
    class names the layer that refused: pricing, risk, calibration or market
    data. A desk's overnight batch depends on this: it values what it can and
    keeps, for each trade it could not value, exactly what was missing.

Convention
    A misspelled argument is a caller's mistake, so it is a plain `ValueError`
    raised before any layer runs. A refusal from a layer derives from
    `HelixError`, through the layer's own class (`PricingError`, `RiskError`,
    `CalibrationError`, `MarketDataError`), with named subclasses for the
    refusals a caller handles on purpose: `MissingMarketInputError`,
    `MissingFixingError`, `ConvergenceError`. Rust returns one error type per
    layer and answers the same questions from the value (`missing_input`,
    `trade`, the `MissingFixing` variant).

What it shows
    1. a closed vocabulary parses many spellings to one member, and back;
    2. a spelling outside the set is refused with what the set accepts;
    3. a member and its code are interchangeable wherever one is taken;
    4. a risk measure is a vocabulary with a grammar;
    5. every refusal names the layer that refused;
    6. a missing market input names what is missing and for which trade;
    7. a batch that values what it can and keeps every refusal.

Market
    `USD_SOFR_CLOSE`, `USD_SOFR_PRINTS` and `MARKET_DATE` from the shared
    `market` module. The market built here holds the USD curve only, on
    purpose, so that a EUR trade has something to be refused for.

Run (from examples/python)
    python -m foundations.errors_and_vocabularies
    cargo run -p helixio-examples --example foundations-errors_and_vocabularies
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

dates, risk = hlx.dates, hlx.risk
Frequency, DayCountFraction = dates.Frequency, dates.DayCountFraction
BusinessDayConvention = dates.BusinessDayConvention

# --- 1. A closed vocabulary parses and prints ----------------------------------
# A term sheet says "semi-annual", a confirmation "6M", a config file
# "semi_annual": the same frequency. Each spelling parses to one member, the
# member prints its canonical code, and the code parses back to the member.
# A class lists its members in the library's order and parses any alias its
# parser accepts ("MODFOLLOWING" is Modified Following).
for spelling, member in (
    ("6M", Frequency.SemiAnnual),
    ("SemiAnnual", Frequency.SemiAnnual),
    ("semi_annual", Frequency.SemiAnnual),
    ("act/360", DayCountFraction.Act360),
    ("MODFOLLOWING", BusinessDayConvention.ModifiedFollowing),
):
    parsed = type(member).parse(spelling)
    print(f"{spelling:<14} -> {parsed.code()}")
    assert parsed == member and type(member).parse(parsed.code()) == member
    assert member != member.code(), "a member is a value, not its string"
members = BusinessDayConvention.members()
print("business-day conventions:", " ".join(m.code() for m in members))
assert BusinessDayConvention.Following in members and len(set(members)) == len(members)

# --- 2. A spelling outside the set is refused ----------------------------------
# "ACT/0" has an invalid denominator and is refused before any
# pricing runs, as a plain ValueError (a caller's mistake, not a layer's). The
# message names the vocabulary, repeats the spelling, and lists every code
# the set accepts. Aliases parse to their canonical code.
try:
    DayCountFraction("ACT/0")
except ValueError as error:
    refusal, message = error, str(error)
else:
    raise AssertionError("ACT/0 must be refused")
print(message)
assert message.startswith("unknown ") and not isinstance(refusal, hlx.HelixError)
accepted = message.split("expected one of: ")[1].split(", ")
assert "ACT/360" in accepted and "ACT/0" not in accepted
for code in accepted:
    canonical = DayCountFraction(code).code()
    assert DayCountFraction(canonical).code() == canonical
print(f"{len(accepted)} day-count spellings accepted, each has a stable canonical code")

# --- 3. A member and its code are interchangeable ------------------------------
# Wherever a parameter takes a vocabulary it takes the typed member or its
# code, and both are the same rule. Sunday 31 January 2027 shows why the rule
# matters: Following rolls it into February, but Modified Following refuses to
# leave the month and goes back to Friday 29 January. Month-end swap dates
# use Modified Following for exactly this reason.
new_york = hlx.Calendar("USNY")
month_end = dt.date(2027, 1, 31)
modified = new_york.adjust(month_end, BusinessDayConvention.ModifiedFollowing)
assert modified == new_york.adjust(month_end, "MODFOLLOWING")
following = new_york.adjust(month_end, BusinessDayConvention.Following)
print(f"{month_end} adjusts to {following} under Following, {modified} under Modified Following")
assert following > month_end and following.month != month_end.month
assert modified < month_end and modified.month == month_end.month

# --- 4. A risk measure is a vocabulary with a grammar --------------------------
# A measure is spelled delta:<axis>[:<basis>[:<aggregation>]][:<scale>]: rate
# risk, against par quotes, one row per quote, in basis points. Parsing the
# spelling and building it from typed parts give the same value. The default
# parts (zero basis, total aggregation) drop out when it prints, and a measure
# that states no scale carries none: the report chooses one. The scale is the
# last segment; anywhere else the spelling is refused.
parsed = risk.Measure("delta:rate:par:ladder:bp")
built = risk.delta(risk.Axis.Rate, basis=risk.Basis.Par, aggregation=risk.Aggregation.Ladder, scale=risk.Scale.Bp)
shortest = risk.delta("rate")
print(f"parsed {parsed.code()}, built {built.code()}, shortest {shortest.code()}")
assert parsed == built and parsed.axis() == risk.Axis.Rate and parsed.scale() == risk.Scale.Bp
assert shortest == risk.Measure("delta:rate:zero:total") and shortest.scale() is None
assert risk.Measure.Npv.axis() is None, "a value has no axis"
assert risk.Scale.Bp.factor() == 1e-4 and risk.Scale.custom(1e6).factor() == 1e6
try:
    risk.Measure("delta:bp:rate")
except ValueError as misplaced:
    print("delta:bp:rate:", str(misplaced).split(";")[0])
else:
    raise AssertionError("a scale before the axis must be refused")

# --- 5. Every refusal names its layer ------------------------------------------
# One failure from each layer, on a USD market that holds the curve and none
# of the SOFR prints. A swap traded on 20 October has accrued overnight
# interest since spot, so pricing refuses for want of a print. The market
# data layer refuses 2 November's own SOFR print, which the New York Fed only
# publishes the next morning. Calibration refuses a curve with no instruments
# to solve for.
usd_curve_only = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_CLOSE)
with_prints = usd_curve_only.with_fixings(USD_SOFR_PRINTS)
sofr, estr = hlx.templates.get("USD-SOFR-OIS"), hlx.templates.get("EUR-ESTR-OIS")
# Trade terms below are made up for illustration.
seasoned = sofr.swap(dt.date(2026, 10, 20)).with_maturity("3Y").with_notional(25e6).with_fixed_rate(0.0379).build()
euro = estr.swap(MARKET_DATE).with_maturity("4Y").with_notional(30e6).with_fixed_rate(0.0241).build()
fresh = sofr.swap(MARKET_DATE).with_maturity("7Y").with_notional(15e6).with_fixed_rate(0.0384).build()


def booked(trade_id, instrument, market):
    """A one-trade book carrying `market`, so a refusal names its trade."""
    book = hlx.Book().add(trade_id, instrument, 1.0)
    book.attach_market(market)
    return book


def refusal_of(attempt):
    """The HelixError a failing call raises; a call that succeeds is a failure."""
    try:
        attempt()
    except hlx.HelixError as error:
        return error
    raise AssertionError("the call was expected to be refused")


last_print = USD_SOFR_PRINTS[-1]
assert with_prints.fixing(last_print[0], last_print[1]) == last_print[2], "a published print is held"
for what, attempt, named, layer in (
    ("a seasoned swap's reset", lambda: booked("SEASONED", seasoned, usd_curve_only).npv(),
     hlx.MissingMarketInputError, hlx.PricingError),
    ("tonight's unpublished print", lambda: with_prints.fixing("USD-SOFR", MARKET_DATE),
     hlx.MissingFixingError, hlx.MarketDataError),
    ("a curve with no instruments", lambda: hlx.calibration.curve(MARKET_DATE, []),
     hlx.CalibrationError, hlx.CalibrationError),
):
    error = refusal_of(attempt)
    print(f"{what:<28} {type(error).__name__:<24} under {layer.__name__}")
    assert type(error) is named and isinstance(error, layer)

# --- 6. A missing input names what and for whom --------------------------------
# A EUR swap on a USD-only market has no curve to discount on. The refusal
# names the kind of input and its key in the spelling the market lists its
# contents in ("discount(EUR)"), and the trade it was missing for, so a batch
# report can say which trade needs which input without parsing prose.
missing = refusal_of(lambda: booked("ESTR-4Y", euro, usd_curve_only).npv())
print(f"kind {missing.kind}, key {missing.key}, trade {missing.trade}")
print("message:", str(missing).split(";")[0])
assert isinstance(missing, hlx.MissingMarketInputError)
assert (missing.kind, missing.key, missing.trade) == ("discount", "EUR", "ESTR-4Y")
assert str(missing).startswith(f"trade {missing.trade}: ")
assert f"{missing.kind}({missing.key})" in str(missing)
assert (missing.kind, missing.key) not in usd_curve_only.contents(), "named as the market lists it"

# --- 7. A batch that values what it can ----------------------------------------
# An overnight run over three trades: the fresh USD swap values; the EUR swap
# lacks its curve; the seasoned USD swap lacks its first accrued print, the
# one fixed on its effective (spot) date. The batch keeps going and keeps,
# per refused trade, the input that stopped it: the morning's to-do list.
valued, refused = [], []
for trade_id, instrument in (("SOFR-7Y", fresh), ("ESTR-4Y", euro), ("SEASONED", seasoned)):
    try:
        valued.append((trade_id, booked(trade_id, instrument, usd_curve_only).npv()))
    except hlx.MissingMarketInputError as error:
        refused.append((trade_id, f"{error.kind}({error.key})"))
for trade_id, value in valued:
    print(f"valued   {trade_id:<9} {value:,.2f}")
for trade_id, needs in refused:
    print(f"refused  {trade_id:<9} needs {needs}")
effective = dict(seasoned.contract_dates())["effective"]
assert [trade_id for trade_id, _ in valued] == ["SOFR-7Y"]
assert refused == [("ESTR-4Y", "discount(EUR)"), ("SEASONED", f"fixing(USD-SOFR@{effective})")]
assert booked("SEASONED", seasoned, with_prints).npv() == seasoned.npv(with_prints), "with its prints it values"
