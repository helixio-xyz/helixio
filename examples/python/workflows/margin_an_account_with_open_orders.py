"""Standard margin of an account with mixed collateral and open orders, in four steps.

What it is
    The initial and maintenance margin of an account whose positions are each
    charged on their own, and what is left to trade with.

Convention
    Margin is what is left after a requirement, so it is positive while the
    account is covered. Rates and haircuts are decimals. Sizes are units of the
    underlying, negative when sold.

What it shows
    1. the account's manager, which settles what it may hold and what counts;
    2. every contribution to the two margin figures;
    3. what open orders reserve, and the funds, leverage and sizes left;
    4. a feed losing confidence and the cash asset losing its peg, which move
       initial margin and leave maintenance margin as it was.

Limitations
    Linear perpetuals and cash-settled options only. The caller supplies the
    rules in force, prices, volatilities and confidences. Settled expiries,
    orders for collateral, fees and liquidation are not worked out.

Market
    Made-up prices. The rules are Derive's published BTC parameters and the ETH
    borrowing rates of its worked example, as read on 2026-12-28 at
    https://docs.derive.xyz/standard-margin, and may have changed since.

Run (from examples/python)
    python -m workflows.margin_an_account_with_open_orders
    cargo run -p helixio-examples --example workflows-margin_an_account_with_open_orders
"""

import datetime as dt

from helixio import products, risk

now = dt.datetime(2026, 12, 28, 8, tzinfo=dt.timezone.utc)
expiry = now + dt.timedelta(days=30)


def rate(initial: float, maintenance: float) -> risk.MarginRate:
    return risk.MarginRate(initial=initial, maintenance=maintenance)


# --- 1. The manager --------------------------------------------------------------
rules = risk.StandardMarginRules(
    markets=[
        risk.StandardMarketRules(
            "BTC",
            perpetual_rate=rate(0.066, 0.05),
            short_options=risk.ShortOptionRules(
                call_spot=rate(0.15, 0.09),
                call_floor=0.13,
                put_spot=rate(0.15, 0.09),
                put_strike=rate(0.13, 0.09),
                uncovered_call=rate(1.2, 1.1),
            ),
        )
    ],
    collateral=[
        risk.CollateralRule("cbBTC", haircut=rate(0.3025, 0.25)),
        risk.CollateralRule("ETH", haircut=rate(0.25, 0.2), borrow_haircut=rate(0.3, 0.24)),
    ],
    contingency=risk.AccountMarginRules(
        confidence_threshold=0.55, confidence_scale=1.0, peg_threshold=0.99, peg_factor=2.0
    ),
)
# The second manager margins by portfolio, so it has no standard rules.
universes = [
    risk.RiskUniverse("Prime", settlement="USDC", managers=[risk.MarginManager("1", rules), risk.MarginManager("5")])
]
universe, manager = risk.resolve_margin_manager(universes, "1")
print(f"manager {manager.id} is in {universe.name}, with {universe.settlement} as cash")

# --- 2. The account --------------------------------------------------------------
perpetual = products.LinearPerpetual("BTC", quote="USDC", settlement="USDC")


def option(label: str, kind: products.OptionKind, strike: float, vol: float, quantity: float) -> risk.MarginOption:
    contract = products.ListedOption("BTC", quote="USDC", strike=strike, expiry=expiry, kind=kind)
    return risk.MarginOption(label, contract, quantity, forward=50_200.0, vol=vol, discount=0.996)


call, put = products.OptionKind.Call, products.OptionKind.Put
orders = [
    risk.OpenOrder(risk.MarginPerpetual("Buy perpetual", perpetual, 0.2, price=50_000.0), price=49_800.0),
    risk.OpenOrder(risk.MarginPerpetual("Sell perpetual", perpetual, -0.5, price=50_000.0), price=50_300.0),
    risk.OpenOrder(option("Sell put", put, 45_000.0, 0.62, -0.5), price=1_500.0),
    risk.OpenOrder(option("Buy call back", call, 52_000.0, 0.57, 1.0), price=2_300.0),
]


def account(spot_confidence: float, cash_price: float) -> risk.StandardMarginAccount:
    market = risk.StandardMarket(
        "BTC",
        spot=50_000.0,
        spot_confidence=spot_confidence,
        options=[option("Short call", call, 52_000.0, 0.57, -1.0), option("Long call", call, 54_000.0, 0.56, 1.0)],
        perpetuals=[risk.MarginPerpetual("Perpetual", perpetual, 0.3, price=50_000.0, unsettled=250.0)],
        orders=orders,
    )
    collateral = [
        risk.CollateralBalance("cbBTC", 0.2, price=50_000.0),
        risk.CollateralBalance("ETH", -1.0, price=1_600.0),
        # The manager does not list it, so it earns nothing.
        risk.CollateralBalance("SOL", 5.0, price=100.0),
    ]
    return risk.StandardMarginAccount(
        "1", cash=10_000.0, cash_price=cash_price, collateral=collateral, markets=[market]
    )


margin = risk.standard_margin(account(1.0, 1.0), universes, as_of=now)
print(f"value {margin.mark_to_market:.2f}, {len(margin.records())} contributions")
for row in margin.records().to_records():
    print(f"{row['item']}, {row['position']}: {row['initial']:.2f} initial, {row['maintenance']:.2f} maintenance")
print(f"initial margin {margin.initial_margin:.2f}, maintenance margin {margin.maintenance_margin:.2f}")

# --- 3. Open orders and what is left ---------------------------------------------
print(f"open orders take {margin.open_orders_margin:.2f}, which leaves {margin.available_funds():.2f}")
print(f"{len(margin.order_records())} orders, {len(margin.capacity_records())} market with a perpetual")
for row in margin.order_records().to_records():
    print(f"{row['order']} at {row['price']:.0f}: {'counted' if row['fills'] else 'not counted'}")
leverage = margin.leverage()
if leverage is not None:
    print(f"leverage {leverage:.4f}")
room = margin.capacity_records().to_records()[0]
print(f"room to buy {room['buy']:.4f} or sell {room['sell']:.4f} of the perpetual")

# --- 4. Charges on initial margin only -------------------------------------------
for name, held in [("low confidence", account(0.5, 1.0)), ("cash at 0.97", account(1.0, 0.97))]:
    moved = risk.standard_margin(held, universes, as_of=now)
    initial = moved.initial_margin - margin.initial_margin
    maintenance = moved.maintenance_margin - margin.maintenance_margin
    print(f"{name}: initial margin moves {initial:.2f}, maintenance margin {maintenance:.2f}")
