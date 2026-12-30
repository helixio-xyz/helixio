"""How far an account is from liquidation, and what closing part of it does, in four steps.

What it is
    The moves of spot, volatility and collateral at which an account no longer
    meets its maintenance margin, and the margin of what is left after part of
    it is closed.

Convention
    Maintenance margin is what is left after the requirement, so the account is
    breached below zero. Moves are relative: -0.1 is a fall of 10%. Costs are
    negative.

What it shows
    1. a perpetual held against cash, where one number is enough;
    2. a put sold against a token that tracks the coin, where three factors
       matter and a surface replaces the number;
    3. puts sold and bought, where a breach is followed by a recovery;
    4. closing part of the perpetual after a fall: too little, and enough.

Limitations
    Prices jump to each move at once, with time unchanged. Slippage is the
    caller's assumption, marks do not react to the closeout, and collateral is
    not sold.

Market
    Made-up prices and made-up rules.

Run (from examples/python)
    python -m workflows.map_liquidation_and_close_part
    cargo run -p helixio-examples --example workflows-map_liquidation_and_close_part
"""

import datetime as dt

from helixio import products, risk

now = dt.datetime(2026, 12, 30, 8, tzinfo=dt.timezone.utc)


def rate(initial: float, maintenance: float) -> risk.MarginRate:
    return risk.MarginRate(initial=initial, maintenance=maintenance)


# --- The rules -------------------------------------------------------------------
contingency = risk.AccountMarginRules(
    confidence_threshold=0.5, confidence_scale=1.0, peg_threshold=0.98, peg_factor=2.0
)
standard_rules = risk.StandardMarginRules(
    markets=[
        risk.StandardMarketRules(
            "BTC",
            perpetual_rate=rate(0.08, 0.05),
            short_options=risk.ShortOptionRules(
                call_spot=rate(0.2, 0.1),
                call_floor=0.1,
                put_spot=rate(0.2, 0.1),
                put_strike=rate(0.1, 0.1),
                uncovered_call=rate(1.0, 1.0),
            ),
        )
    ],
    collateral=[risk.CollateralRule("BTC token", haircut=rate(0.3, 0.2))],
    contingency=contingency,
)
universes = [risk.RiskUniverse("Main", settlement="USDC", managers=[risk.MarginManager("1", standard_rules)])]
portfolio_rules = risk.UnderlyingMarginRules(
    scenarios=risk.MarginScenario.grid(0.02, 2),
    vol_shock=risk.VolShockRules(
        up=0.2, down=0.1, short_term_power=0.3, long_term_power=0.1, min_days=1.0, min_vol_up=0.0, min_vol_down=0.0
    ),
    skew=risk.SkewRules(
        linear_cap=0.1,
        linear_cap_slope=0.0,
        abs_cap=0.1,
        abs_cap_slope=0.0,
        min_width=0.05,
        width_scale=2.0,
        width_vol=0.5,
    ),
    forward=risk.ForwardRules(up=0.01, down=-0.01, add_factor=1.0, mult_factor=0.0),
    discount=risk.OptionDiscountRules(long_factor=1.0, long_rate=0.0, short_factor=1.0, short_rate=0.0),
    loss_factor=rate(1.3, 1.0),
    perpetual_rate=rate(0.02, 0.01),
    short_option_rate=rate(0.01, 0.005),
)
ranges = {
    "spot": risk.ShockRange(-0.4, 0.4, steps=16),
    "vol": risk.ShockRange(-0.5, 0.5, steps=2),
    "collateral": risk.ShockRange(-0.2, 0.0, steps=2),
}


def option(label: str, strike: float, days: int, quantity: float) -> risk.MarginOption:
    contract = products.ListedOption(
        "BTC", quote="USDC", strike=strike, expiry=now + dt.timedelta(days=days), kind=products.OptionKind.Put
    )
    return risk.MarginOption(label, contract, quantity, forward=80_000.0, vol=0.5, discount=1.0)


# --- 1. One threshold ------------------------------------------------------------
contract = products.LinearPerpetual("BTC", quote="USDC", settlement="USDC")
long = risk.MarginPerpetual("Long", contract, 1.0, price=80_000.0)
perpetual_only = risk.StandardMarginAccount(
    "1", cash=10_000.0, markets=[risk.StandardMarket("BTC", spot=80_000.0, perpetuals=[long])]
)
boundary = risk.liquidation_boundary(perpetual_only, as_of=now, universes=universes, **ranges)
print(f"maintenance margin {boundary.maintenance_margin:.2f}")
print(boundary.explanation())

# --- 2. Three factors ------------------------------------------------------------
put = option("Short put", 75_000.0, 30, -1.0)
with_token = risk.StandardMarginAccount(
    "1",
    collateral=[risk.CollateralBalance("BTC token", 0.25, price=80_000.0)],
    markets=[risk.StandardMarket("BTC", spot=80_000.0, options=[put])],
)
boundary = risk.liquidation_boundary(with_token, as_of=now, universes=universes, tracking=["BTC token"], **ranges)
print(boundary.explanation())
print(f"{len(boundary.surface_records())} rows in the surface")
for row in boundary.surface_records().to_records():
    breach = f"{row['crossing']} at spot {row['spot_shock']:.4f}" if row["crossing"] else "no change of coverage"
    print(
        f"  vol {row['vol_shock']:.1f}, collateral {row['collateral_shock']:.1f}: "
        f"margin {row['maintenance_margin']:.2f}, {breach}"
    )

# --- 3. A breach and a recovery --------------------------------------------------
spread = [option("Sold", 80_000.0, 2, -1.0), option("Bought", 72_000.0, 2, 2.0)]
bucket = risk.MarginBucket("BTC", spot=80_000.0, rules=portfolio_rules, options=spread)
backspread = risk.MarginAccount("USDC", cash=6_500.0, buckets=[bucket], rules=contingency)
boundary = risk.liquidation_boundary(backspread, as_of=now, **ranges)
print(boundary.explanation())
print(f"{len(boundary.records())} changes of coverage along one factor")
for row in boundary.records().to_records():
    print(f"  {row['factor']} {row['shock']:.4f}: {row['crossing']}")

# --- 4. Closing part of it -------------------------------------------------------
fallen = risk.shock_margin_account(perpetual_only, spot=-0.09)
assumed = risk.CloseoutAssumption(
    "BTC", price_spread=0.001, vol_spread=0.02, linear_depth=0.25, option_depth=0.25
)
for fraction in [0.1, 0.5]:
    closeout = risk.partial_closeout(
        fallen,
        [risk.PartialClose("BTC", "Long", fraction)],
        assumptions=[assumed],
        perpetual_fee=0.0005,
        as_of=now,
        universes=universes,
    )
    row = closeout.records().to_records()[0]
    print(f"closing {row['quantity']:.2f}: slippage {row['slippage']:.2f}, fee {row['fee']:.2f}")
    print(f"  {closeout.explanation()}")
