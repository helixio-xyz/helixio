"""Hedging an option package with a perpetual through expiry, in four steps.

What it is
    A desk buys 10 straddles and trades a perpetual against their delta once a
    day until they expire. The replay gives the P&L of each leg and of the hedge,
    the same total split by cause, and the margin each hedge trade needs.

Convention
    Sizes are signed, positive for a buy. P&L and funding are positive when
    received. A period includes the trades at its start and not those at its end.
    An option settles at the mark observed at its expiry, and one close at that
    time ends the hedge.

What it shows
    1. a straddle built from two options, and the hedge its delta asks for;
    2. each day's P&L by cause, with what is left unexplained;
    3. the margin before and after each hedge trade;
    4. the legs, the hedge and the interest summing to the total, and the same
       events given twice, which close the hedge once.

Limitations
    The caller supplies every mark, market, trade and rate. Margin is a rate on
    the hedge's own notional: no offset against the options and no margin on
    options sold. One financing rate applies to cash held and owed.

Market
    Made-up data for illustration.

Run (from examples/python)
    python -m workflows.hedge_option_package
    cargo run -p helixio-examples --example workflows-hedge_option_package
"""

import datetime as dt
import math

from helixio import products, risk

start = dt.datetime(2026, 12, 21, 8, tzinfo=dt.timezone.utc)
days = 4


def at(day: int) -> dt.datetime:
    return start + dt.timedelta(days=day)


# --- 1. The package and its hedge ------------------------------------------------
call, put = (
    products.ListedOption("ETH", quote="USDC", strike=3_000.0, expiry=at(days), kind=kind)
    for kind in (products.OptionKind.Call, products.OptionKind.Put)
)
package = products.OptionPackage.straddle(call, put, 10.0)
perpetual = products.LinearPerpetual("ETH", quote="USDC", settlement="USDC", quantity_increment=0.1)

forwards = [3_010.0, 3_080.0, 2_960.0, 3_120.0, 3_150.0]
marks = [3_008.0, 3_079.0, 2_961.0, 3_121.0, 3_150.0]
vols = [0.60, 0.62, 0.66, 0.60, 0.60]

events, observations = [], []
held = 0.0
for day, (forward, mark, vol) in enumerate(zip(forwards, marks, vols, strict=True)):
    now = at(day)
    market = risk.OptionMarket(now, forward, vol, discount=math.exp(-0.04 * call.expiry_years(now)))
    # The options are marked 2 above the model until they settle.
    above = 2.0 if day < days else 0.0
    legs = [
        risk.LegObservation(risk.MarkPrice(now, option.model_price(market, now) + above), market)
        for option in (call, put)
    ]
    observations.append(risk.PackageObservation(now, legs, [risk.MarkPrice(now, mark)], financing_rate=0.05))
    if day == days:
        events.append(risk.LedgerEvent.close("close", now, mark + 1.0, fee=2.0))
        continue
    delta = 10.0 * (call.delta(market, now) + put.delta(market, now))
    trade = -round(delta, 1) - held
    held += trade
    price = mark + math.copysign(1.0, trade)
    events.append(risk.LedgerEvent.trade(f"h{day + 1}", now, round(trade, 1), price, fee=2.0))
    print(f"day {day}: package delta {delta:.2f}, hedge {held:.1f}")

# --- 2. The P&L by cause ---------------------------------------------------------
executions = [risk.LegExecution(82.0, entry_fee=5.0), risk.LegExecution(72.0, entry_fee=5.0)]
rates = [risk.FundingRate(start, 0.00001, 3_000.0)]


def replay(given: list[risk.LedgerEvent]) -> risk.DeltaHedgeReport:
    hedge = risk.PerpetualHedge(
        perpetual,
        given,
        initial_margin_rate=0.05,
        maintenance_margin_rate=0.03,
        rates=rates,
        max_rate_age=dt.timedelta(days=30),
    )
    return risk.replay_delta_hedge(
        package, executions, [hedge], observations, at(days + 1), max_mark_age=dt.timedelta(0)
    )


report = replay(events)
causes = ("delta", "gamma", "theta", "volatility", "financing", "funding", "execution", "residual")
periods = report.records().to_dict()
print(f"{len(report.records())} periods")
for day in range(len(report.records())):
    split = ", ".join(f"{cause} {periods[cause][day]:.2f}" for cause in causes)
    print(f"day {day}: P&L {periods['pnl'][day]:.2f} = {split}")
whole = report.attribution()
split = ", ".join(f"{cause} {getattr(whole, cause):.2f}" for cause in causes)
print(f"total {report.total():.2f} {report.settlement} = {split}")
assert abs(whole.total() - report.total()) < 1e-6

# --- 3. The margin of each hedge trade -------------------------------------------
rows = report.rebalance_records().to_dict()
print(f"{len(report.rebalance_records())} hedge trades")
for i in range(len(report.rebalance_records())):
    print(
        f"{rows['id'][i]}: hedge {rows['quantity_before'][i]:.1f} to {rows['quantity_after'][i]:.1f}, "
        f"initial margin {rows['initial_margin_before'][i]:.2f} to {rows['initial_margin_after'][i]:.2f} "
        f"({rows['initial_margin_change'][i]:+.2f}), "
        f"maintenance margin {rows['maintenance_margin_before'][i]:.2f} to "
        f"{rows['maintenance_margin_after'][i]:.2f} ({rows['maintenance_margin_change'][i]:+.2f})"
    )

# --- 4. Reconciled, and closed once ----------------------------------------------
legs = report.leg_records().to_dict()
print(f"{len(report.leg_records())} legs")
for i in range(len(report.leg_records())):
    print(
        f"{legs['label'][i]}: paid {legs['entry_cash'][i]:.2f}, settled {legs['exit_cash'][i]:.2f}, "
        f"fees {legs['fees'][i]:.2f}, P&L {legs['pnl'][i]:.2f}"
    )
hedge = report.hedge("ETH")
assert hedge is not None and hedge.closed_at == at(days)
print(f"hedge P&L {hedge.pnl:.2f}, interest {report.interest:.2f}")
print(f"legs, hedge and interest {sum(legs['pnl']) + hedge.pnl + report.interest:.2f}")
twice = replay(events + events).hedge("ETH")
assert twice is not None
closes = twice.ledger.records().to_dict()["kind"].count("close")
print(f"events given twice: {closes} close, hedge P&L {twice.pnl:.2f}")
