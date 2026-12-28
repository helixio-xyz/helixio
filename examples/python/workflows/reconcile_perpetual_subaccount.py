"""Perpetual trades from booking to close and a venue's statement, in five steps.

What it is
    A long BTC and a short ETH perpetual in one subaccount, from the contract
    definitions in force to the statement the venue sends.

Convention
    Sizes are signed, positive for a buy. Trading P&L and funding are positive
    when received, and fees and borrowing are positive when paid. Rates are
    decimals an hour, positive when a long position pays. The venue settles P&L
    and funding whenever a size changes, so each such event states a price.

What it shows
    1. definitions read on a date, with the terms the sources disagree on
       refused, and no definition before the date;
    2. both trades through a change in the sign of funding, a partial reduction
       and a close;
    3. funding settled, pending, cumulative and projected, before the close;
    4. the long position at each kind of price;
    5. each trade's P&L, and where the subaccount's statement differs.

Limitations
    The funding rates are given, since the terms that would work them out are
    unresolved. Margin is not worked out.

Market
    The definitions are from Derive's public documentation and instrument
    metadata, read on 28 December 2026. Trades, prices, rates and the statement
    are made up.

Run (from examples/python)
    python -m workflows.reconcile_perpetual_subaccount
    cargo run -p helixio-examples --example workflows-reconcile_perpetual_subaccount
"""

import datetime as dt

from helixio import products, risk

Event = risk.LedgerEvent
start = dt.datetime(2026, 12, 29, tzinfo=dt.timezone.utc)


def after(hours: int) -> dt.datetime:
    return start + dt.timedelta(hours=hours)


# --- 1. The definitions in force -------------------------------------------------
# Each source and when it was read. The definitions are taken as in force from the
# last reading, since none of the sources says since when its terms have held.
def read(hour: int, minute: int, second: int) -> dt.datetime:
    return dt.datetime(2026, 12, 28, hour, minute, second, tzinfo=dt.timezone.utc)


MARKETS = ("docs.derive.xyz/perpetuals", read(12, 52, 8))
FUNDING = ("docs.derive.xyz/perp-funding", read(12, 52, 8))
METADATA = ("api.derive.xyz/v3/public/get_instrument", read(12, 52, 22))
PRODUCTS = ("docs.derive.xyz/supported-products", read(13, 12, 59))


def derive(coin: str, step: float) -> products.PerpetualDefinition:
    readings = [
        ("settlement", "USDC", PRODUCTS),
        ("multiplier", "size x spot", FUNDING),
        ("quantity_increment", str(step), METADATA),
        ("index_source", f"{coin}-USD", METADATA),
        ("mark_source", "spot + 30 minute TWAP of perp less spot", PRODUCTS),
        ("funding_interval_hours", "settled continuously", PRODUCTS),
        ("interest_rate", "0.00125% / hour", MARKETS),
        ("interest_bound", "0.00625%", MARKETS),
        ("convergence_hours", "16 hours", MARKETS),
        ("convergence_hours", "8", FUNDING),
        ("max_rate", "0.017123% / hour", MARKETS),
        ("max_rate", "0.057% per hour", FUNDING),
        ("max_rate", "0.000171232876", METADATA),
        ("min_rate", "-0.017123% / hour", MARKETS),
        ("min_rate", "-0.057% per hour", FUNDING),
        ("min_rate", "-0.000171232876", METADATA),
    ]
    return products.PerpetualDefinition(
        "Derive",
        "1",
        f"{coin}-PERP",
        PRODUCTS[1],
        underlying=coin,
        quote="USDC",
        settlement="USDC",
        multiplier=1.0,
        quantity_increment=step,
        index_source=f"{coin}-USD",
        mark_source="spot + 30 minute TWAP of perp less spot",
        funding_interval_hours=0.0,
        interest_rate=0.0000125,
        interest_bound=0.0000625,
        unresolved=["convergence_hours", "max_rate", "min_rate"],
        evidence=[products.TermEvidence(term, value, *source) for term, value, source in readings],
    )


definitions = products.PerpetualDefinitions([derive("BTC", 0.0001), derive("ETH", 0.001)])
btc = definitions.in_force("Derive", "1", "BTC-PERP", start)
eth = definitions.in_force("Derive", "1", "ETH-PERP", start)
print(f"{btc.instrument}: step {btc.contract().quantity_increment}, index {btc.index_source()}")
for ask in (btc.funding_policy, lambda: definitions.in_force("Derive", "1", "BTC-PERP", after(-24))):
    try:
        ask()
    except ValueError as refusal:
        print(f"refused: {refusal}")

# --- 2. Both trades --------------------------------------------------------------
# Longs pay 0.001% an hour for three hours, and are then paid 0.002%.
day = dt.timedelta(days=1)


def rates(index: float) -> list[risk.FundingRate]:
    return [risk.FundingRate(start, 0.00001, index), risk.FundingRate(after(3), -0.00002, index)]


long_events = [
    Event.trade("b1", start, 2.0, 60_000.0, fee=36.0),
    Event.cash("b2", start, 20_000.0, sequence=1),
    Event.trade("b3", after(6), -0.5, 61_000.0, fee=9.15, settlement_price=60_990.0),
    Event.close("b4", after(8), 60_800.0, fee=27.36, settlement_price=60_810.0),
]
short_events = [
    Event.trade("e1", start, -10.0, 3_000.0, fee=9.0),
    Event.collateral("e2", start, 5_000.0, sequence=1),
    Event.trade("e3", after(6), 4.0, 2_900.0, fee=3.48, settlement_price=2_902.0),
    Event.borrowing("e4", after(7), 1.25),
    Event.close("e5", after(8), 2_980.0, fee=5.36, settlement_price=2_979.0),
]
long_open = risk.PerpetualLedger(btc.contract(), start)
short_open = risk.PerpetualLedger(eth.contract(), start)
long = long_open.replay(long_events, after(12), rates=rates(60_000.0), max_rate_age=day)
short = short_open.replay(short_events, after(12), rates=rates(3_000.0), max_rate_age=day)
for ledger in (long, short):
    rows = ledger.records().to_dict()
    for i in range(len(ledger.records())):
        print(
            f"{rows['id'][i]} {rows['kind'][i]}: trading {rows['trading'][i]:.2f}, "
            f"funding {rows['funding'][i]:.2f}, held {rows['quantity'][i]:.1f}, cash {rows['cash'][i]:.2f}"
        )
again = long.replay(long_events, after(13), rates=rates(60_000.0), max_rate_age=day)
print(f"delivered again: cash {again.cash:.2f}, pending funding {again.pending_funding:.2f}")

# --- 3. Funding before the close -------------------------------------------------
early = long_open.replay(long_events[:3], after(7), rates=rates(60_000.0), max_rate_age=day)
projected = early.project_funding(after(15), rates=rates(60_000.0), max_rate_age=day)
print(
    f"funding settled {early.funding_settled:.2f}, pending {early.pending_funding:.2f}, "
    f"cumulative {early.cumulative_funding():.2f}, next 8 hours {projected.closing_accrued:.2f}"
)

# --- 4. Each kind of price -------------------------------------------------------
prices = risk.PerpetualPrices(
    after(7), index=60_900.0, last=61_050.0, mid=61_010.0, mark=61_000.0, theoretical=60_930.0
)
value = risk.value_perpetual(early, prices, funding_hours=8.0, max_price_age=dt.timedelta(0))
rows = value.records().to_dict()
for kind, price, basis, unrealised in zip(rows["kind"], rows["price"], rows["basis"], rows["unrealised"]):
    print(f"{kind} {price:.2f}: basis {basis:.2f}, P&L from entry {unrealised:.2f}")
print(f"fair basis {value.fair_basis:.2f}, funding for +1 bp an hour {value.funding_sensitivity:.2f}")

# --- 5. The trades and the statement ---------------------------------------------
trades = [
    risk.attribute_perpetual("T1", "BTC-PERP", long_open, long),
    risk.attribute_perpetual("T2", "ETH-PERP", short_open, short),
]
for t in trades:
    print(
        f"{t.trade} {t.total():.2f} = trading {t.trading():.2f} + funding {t.funding():.2f} "
        f"- fees {t.fees:.2f} - borrowing {t.borrowing:.2f}; collateral moved {t.collateral_moved:.2f}"
    )
statement = risk.SubaccountStatement(
    "42",
    "USDC",
    start,
    after(12),
    positions={},
    opening_cash=0.0,
    trading_settled=2_220.0,
    funding_settled=5.08,
    fees=90.35,
    borrowing=1.25,
    cash_moved=20_000.0,
    closing_cash=22_133.48,
)
report = risk.reconcile_subaccount(trades, statement)
for line in report.differences(0.005):
    print(f"{line.item}: trades {line.trades:.2f}, statement {line.statement:.2f}, difference {line.difference():.2f}")
print(f"trades kept: {', '.join(t.trade for t in report.trades)}")
