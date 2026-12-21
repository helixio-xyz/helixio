"""Predicting a book's P&L from its risk and reconciling it to the explain, in eight steps.

What it is
    Two ways to say why a book made what it made between two markets. The
    prediction reads the risk at the first market and multiplies it by each
    input's move (first order), then adds one second-order pass along the
    whole move (the quadratic). The explain revalues the book step by step,
    one risk axis at a time, so its legs add up to the actual P&L exactly.
    The reconciliation lines the two up by axis and names what each leg holds
    beyond its first order: its own gamma, its cross gamma with the axes
    moved before it, and a residual.

Convention
    Values are in USD, the book's reporting currency: a EUR trade is valued
    in EUR and converted to USD, so it carries rate risk and FX risk. A
    prediction's inputs are the curves' pillars and the FX spot, not the
    quotes on the sheet. Both readings are within one day and do no IO.

What it shows
    1. a close, and a book with rate and FX risk;
    2. the sheet re-marked: a second market and the actual P&L;
    3. the prediction: first order per axis, the quadratic, a small residual;
    4. the explain: one revaluation per axis, summing to the actual P&L;
    5. the reconciliation: each leg's difference, decomposed;
    6. the ladder's order decides which leg carries the cross gamma;
    7. twice the move: about twice the first order, four times the quadratic;
    8. a curve shock has no parameter: the prediction refuses, the explain does not.

Limitations
    No overnight print is published between the two markets, so neither
    reading has a reset step; `workflows.sofr_desk_day` shows that one.
    `Book.predicted_pnl(as_of1, as_of2)` reads the same prediction off a
    market source and is left out: it fetches, and these examples run offline.

Market
    `USD_SOFR_CLOSE`, `EUR_CLOSE` and `FX_SPOTS` from the shared `market`
    module. The re-mark (`USD_MOVE_BP`, `EUR_MOVE_BP`, `EURUSD_MOVE`) is
    made-up data for illustration.

Run (from examples/python)
    python -m workflows.predict_and_reconcile_pnl
    cargo run -p helixio-examples --example workflows-predict_and_reconcile_pnl
"""

import helixio as hlx
from market import EUR_CLOSE, FX_SPOTS, MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration: the move from the close to the re-mark. USD
# par rates rise most in the belly, every EUR par rate falls 2bp, and EUR/USD
# rises half a cent.
USD_MOVE_BP = {
    "1M": 1.0, "3M": 1.0, "6M": 2.0, "1Y": 3.0, "2Y": 5.0, "3Y": 6.0,
    "5Y": 7.0, "7Y": 6.0, "10Y": 4.0, "15Y": 3.0, "20Y": 2.0, "30Y": 2.0,
}  # fmt: skip
EUR_MOVE_BP = -2.0
EURUSD_MOVE = 0.0050
EURUSD = {(base, quote): rate for base, quote, rate in FX_SPOTS}[("EUR", "USD")]


def marked(scale: float) -> hlx.MarketContext:
    """The close with `scale` times the move applied to every quote and bootstrapped again."""
    usd = {t: {k: r + scale * USD_MOVE_BP[k] * 1e-4 for k, r in s.items()} for t, s in USD_SOFR_CLOSE.items()}
    eur = {t: {k: r + scale * EUR_MOVE_BP * 1e-4 for k, r in s.items()} for t, s in EUR_CLOSE.items()}
    return (
        hlx.MarketContext(MARKET_DATE)
        .with_recipe_quotes("USD", usd)
        .with_recipe_quotes("EUR", eur)
        .with_fx_rates([("EUR", "USD", EURUSD + scale * EURUSD_MOVE)])
    )


def moved(table: hlx.Records, column: str) -> dict[str, float]:
    """A table's `column` by axis, for the axes where it is not zero."""
    rows = table.to_dict()
    return {axis: value for axis, value in zip(rows["axis"], rows[column]) if value != 0.0}


# --- 1. Mark the close and build the book ---------------------------------------
# Three swaps traded today: a USD SOFR 5Y receiver, a USD SOFR 10Y payer and a
# EUR ESTR 7Y receiver. The book reports in USD, so the EUR swap's value is its
# EUR value times the EUR/USD rate: that product is where rates and FX meet.
close = marked(0.0)
sofr, estr = hlx.templates.get("USD-SOFR-OIS"), hlx.templates.get("EUR-ESTR-OIS")
usd_5y = sofr.swap(MARKET_DATE).with_maturity("5Y").with_notional(40e6).with_fixed_rate(0.0372).build()
usd_10y = (
    sofr.swap(MARKET_DATE).with_maturity("10Y").with_notional(25e6).with_side(hlx.products.Side.Payer).with_fixed_rate(0.0390).build()
)
eur_7y = estr.swap(MARKET_DATE).with_maturity("7Y").with_notional(30e6).with_fixed_rate(0.0240).build()
book = hlx.Book().add("USD-5Y-RCV", usd_5y, 1.0).add("USD-10Y-PAY", usd_10y, 1.0).add("EUR-7Y-RCV", eur_7y, 1.0)
book = book.reporting_in("USD")


def value(market: hlx.MarketContext) -> float:
    """The book by hand: the USD swaps, plus the EUR swap in USD."""
    return usd_5y.npv(market) + usd_10y.npv(market) + eur_7y.npv(market, "USD")


value_close, eur_close = value(close), eur_7y.npv(close, "USD")
print(f"book at the close: {value_close:,.2f} USD, of which the EUR swap {eur_close:,.2f} USD")

# --- 2. Re-mark the sheet ------------------------------------------------------
# The same recipe on the moved quotes gives a second market of the same shape:
# the same curves and pillars, at other values. The actual P&L is the book's
# value on it less its value at the close.
remark = marked(1.0)
actual = value(remark) - value_close
print(f"actual P&L on the re-mark: {actual:,.2f}")
assert remark.contents() == close.contents(), "the same shape"

# --- 3. The prediction from risk -----------------------------------------------
# One row per market input (a curve pillar, the FX spot): the book's risk to it
# at the close times its move. Their sum is the first order. The quadratic is
# one second-order pass along the whole move; what both leave is the residual.
# A converted value is linear in spot, so the FX first order is the EUR
# swap's USD value times spot's relative move.
predicted = hlx.risk.predicted_pnl(book, close, remark)
first = moved(predicted.by_axis(), "value")
print(f"first order by axis over {len(predicted.records())} inputs:", {a: round(v, 2) for a, v in first.items()})
print(f"first order {predicted.first_order():,.2f} + quadratic {predicted.quadratic():,.2f}")
print(f"residual {predicted.residual():.2f} of actual {predicted.actual():,.2f}")
assert abs(predicted.actual() - actual) < 1e-6 and predicted.resets() == 0.0
assert abs(sum(predicted.records().to_dict()["value"]) - predicted.first_order()) < 1e-6
assert abs(first["fx"] - eur_close * EURUSD_MOVE / EURUSD) < 1e-6
assert abs(first["rate"] + first["fx"] - predicted.first_order()) < 1e-6
miss = predicted.actual() - predicted.first_order()
assert abs(miss - predicted.quadratic()) < 0.01 * abs(predicted.quadratic()), "first order misses by the quadratic"
assert abs(miss - predicted.quadratic() - predicted.residual()) < 1e-6

# --- 4. The explain by revaluation ---------------------------------------------
# The ladder moves one axis at a time, in its default order (rates before FX),
# and revalues the book after each step. The legs are differences of values,
# so they add up to the actual P&L with nothing left over.
explained = hlx.risk.explain_pnl(book, close, remark)
legs = moved(explained.records(), "value")
print("explain legs:", {a: round(v, 2) for a, v in legs.items()}, f"sum {explained.explained():,.2f}")
assert explained.order() == hlx.risk.default_order() and list(legs) == ["rate", "fx"]
assert abs(explained.explained() - actual) < 1e-6 and abs(explained.actual() - actual) < 1e-6
eur_remark = eur_7y.npv(remark, "USD")
assert abs(legs["fx"] - eur_remark * EURUSD_MOVE / (EURUSD + EURUSD_MOVE)) < 1e-6, "FX moved last"

# --- 5. The reconciliation -----------------------------------------------------
# Leg by leg: the first order, the revaluation, and their difference split
# into own gamma (the axis's own curvature), cross gamma (with the axes moved
# before it) and a residual. Rates and FX cross through the EUR swap: spot's
# move acting on the EUR value's move. It lands on the FX leg, which moved
# second, and is what that leg holds beyond its first order.
reconciled = hlx.risk.reconcile(predicted, explained)
rows = reconciled.records().to_dict()
for i, axis in enumerate(rows["axis"]):
    terms = [rows[c][i] for c in ("predicted", "explained", "difference", "own_gamma", "cross_gamma", "residual")]
    assert abs(terms[2] - (terms[1] - terms[0])) < 1e-9
    assert abs(terms[2] - (terms[3] + terms[4] + terms[5])) < 1e-9
    if terms[1] != 0.0:
        print(f"{axis:>5}: " + " ".join(f"{term:>10,.2f}" for term in terms))
cross = moved(reconciled.records(), "cross_gamma")
print(f"total difference {reconciled.total_difference():,.2f}, total residual {reconciled.total_residual():.2f}")
assert list(cross) == ["fx"] and moved(reconciled.records(), "own_gamma").keys() == {"rate"}
by_hand = legs["fx"] - first["fx"]
assert abs(cross["fx"] - by_hand) < 0.01 * abs(by_hand), "the FX leg's excess over its first order"
assert abs(reconciled.total_difference() - miss) < 1e-6
assert abs(reconciled.total_residual() - predicted.residual()) < 1e-6
assert abs(reconciled.total_residual()) < 1e-4 * abs(actual), "small against the move"

# --- 6. The ladder's order -----------------------------------------------------
# Move FX first and its leg is exactly its first order: spot moved on the EUR
# swap's value at the close. The cross gamma moves to the rate leg. The total,
# the prediction and the total residual do not depend on the order.
fx_first = hlx.risk.explain_pnl(book, close, remark, [hlx.risk.Axis.Fx, hlx.risk.Axis.Rate])
swapped = hlx.risk.reconcile(predicted, fx_first)
legs_fx_first, cross_fx_first = moved(fx_first.records(), "value"), moved(swapped.records(), "cross_gamma")
print("FX first:", {a: round(v, 2) for a, v in legs_fx_first.items()}, "cross gamma on", list(cross_fx_first))
assert abs(legs_fx_first["fx"] - first["fx"]) < 1e-6 and abs(fx_first.explained() - actual) < 1e-6
assert abs(cross_fx_first["rate"] - cross["fx"]) < 1e-9
assert abs(swapped.total_residual() - reconciled.total_residual()) < 1e-6

# --- 7. Twice the move ---------------------------------------------------------
# Double every quote's move. The first order roughly doubles (the pillars
# the risk is read on are not quite linear in the quotes), the quadratic
# quadruples and the residual, third order, grows about eightfold: the
# prediction is a reading for small moves, and the residual says when a move
# is no longer small.
doubled = hlx.risk.predicted_pnl(book, close, marked(2.0))
ratios = [
    doubled.first_order() / predicted.first_order(),
    doubled.quadratic() / predicted.quadratic(),
    doubled.residual() / predicted.residual(),
]
print(f"twice the move: quadratic {doubled.quadratic():,.2f}, residual {doubled.residual():.2f}")
print("ratios, first order, quadratic, residual:", " ".join(f"{ratio:.2f}" for ratio in ratios))
assert 1.9 < ratios[0] < 2.1 and 3.9 < ratios[1] < 4.1 and 7.0 < ratios[2] < 9.0

# --- 8. A move the prediction cannot see ---------------------------------------
# A scenario that shifts the par quotes bootstraps again, like the re-mark, and
# predicts. One that shocks the curves themselves moves no pillar: the risk
# has no coordinate for it, so the prediction refuses and the explain, which
# only revalues, attributes it.
quotes_up = close.under(hlx.Scenario("quotes +5bp").shift("rate_quotes(discount(USD))", 0.0005))
print(f"quotes +5bp predicts {hlx.risk.predicted_pnl(book, close, quotes_up).first_order():,.2f} to first order")
curves_up = close.under(hlx.Scenario("curves +5bp").shift("rate", 0.0005))
try:
    hlx.risk.predicted_pnl(book, close, curves_up)
except ValueError as refused:
    assert "scenario shock" in str(refused)
else:
    raise AssertionError("a curve shock must not be predicted")
shocked = hlx.risk.explain_pnl(book, close, curves_up)
print(f"curves +5bp: prediction refused, explained {shocked.explained():,.2f}")
assert list(moved(shocked.records(), "value")) == ["rate"]
