"""Margin a hedged and an unhedged account under the manager in force, and explain the difference.

What it is
    One statement of what a subaccount holds, margined by the standard or the
    portfolio rules of the manager it has on the date, and the reasons two
    margins differ.

Convention
    Margin is what is left after the requirement, so it is positive while the
    account is covered. A comparison is the second less the first. Moves are
    relative: -0.1 is a fall of 10%.

What it shows
    1. the manager and rules in force before and after a change;
    2. a perpetual with and without a put, under both methods, and why the put
       costs standard margin and frees portfolio margin;
    3. each margin against a dated snapshot, item by item;
    4. the fall in spot that breaches each account;
    5. stressed prices, volatility, collateral, feeds and liquidity, one at a time
       and together;
    6. closing part of a breached account, with slippage and fees.

Limitations
    The snapshot is figures the caller supplies. Portfolio margin takes no open
    orders. Slippage is the caller's assumption.

Market
    Made-up prices, rules and snapshots.

Run (from examples/python)
    python -m workflows.explain_account_margin
    cargo run -p helixio-examples --example workflows-explain_account_margin
"""

import datetime as dt

from helixio import products, risk

now = dt.datetime(2026, 12, 30, 8, tzinfo=dt.timezone.utc)
first = dt.datetime(2026, 12, 1, tzinfo=dt.timezone.utc)
change = dt.datetime(2026, 12, 15, tzinfo=dt.timezone.utc)


def rate(initial: float, maintenance: float) -> risk.MarginRate:
    return risk.MarginRate(initial=initial, maintenance=maintenance)


# --- The rules: manager 1 is standard and manager 2 margins by portfolio ---------
contingency = risk.AccountMarginRules(
    confidence_threshold=0.5, confidence_scale=0.4, peg_threshold=0.98, peg_factor=2.0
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
portfolio_rules = risk.UnderlyingMarginRules(
    scenarios=risk.MarginScenario.grid(0.05, 3),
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
rulebook = risk.MarginRulebook(
    first,
    universes=[
        risk.RiskUniverse(
            "Main", settlement="USDC", managers=[risk.MarginManager("1", standard_rules), risk.MarginManager("2")]
        )
    ],
    portfolio=[
        risk.PortfolioManagerRules(
            "2",
            markets=[risk.PortfolioMarketRules("BTC", portfolio_rules)],
            collateral=[
                risk.PortfolioCollateralRule(risk.CollateralRule("BTC token", haircut=rate(0.1, 0.05)), tracks="BTC")
            ],
            contingency=contingency,
        )
    ],
)

# --- The accounts ----------------------------------------------------------------
long = risk.MarginPerpetual(
    "Long", products.LinearPerpetual("BTC", quote="USDC", settlement="USDC"), 1.0, price=80_000.0
)
put = risk.MarginOption(
    "Put",
    products.ListedOption(
        "BTC", quote="USDC", strike=78_000.0, expiry=now + dt.timedelta(days=30), kind=products.OptionKind.Put
    ),
    1.0,
    forward=80_000.0,
    vol=0.5,
    discount=1.0,
)
token = risk.CollateralBalance("BTC token", 0.05, price=80_000.0)


def account(name: str, cash: float, options: list[risk.MarginOption]) -> risk.Subaccount:
    market = risk.StandardMarket("BTC", spot=80_000.0, options=options, perpetuals=[long])
    return risk.Subaccount(name, cash=cash, collateral=[token], markets=[market])


unhedged = account("Unhedged", 15_000.0, [])
hedged = account("Hedged", 11_500.0, [put])

# --- 1. The manager in force -----------------------------------------------------
history = [risk.ManagerAssignment("Hedged", "1", first), risk.ManagerAssignment("Hedged", "2", change)]
for as_of in [change - dt.timedelta(days=1), change]:
    in_force = risk.resolve_subaccount_manager("Hedged", history, [rulebook], as_of=as_of)
    print(f"{as_of:%Y-%m-%d}: manager {in_force.manager} margins by {in_force.method()} rules")

# --- 2. Hedged against unhedged --------------------------------------------------
margins = {}
for manager in ["1", "2"]:
    for held, name in [(unhedged, "Unhedged"), (hedged, "Hedged")]:
        assignment = risk.ManagerAssignment(name, manager, first)
        margin = risk.account_margin(held, [assignment], [rulebook], as_of=now)
        margins[name, manager] = margin
        print(
            f"{name}, {margin.method()}: value {margin.mark_to_market():.2f}, "
            f"available {margin.available_funds():.2f}, maintenance {margin.maintenance_margin():.2f}"
        )
    comparison = risk.compare_margins(margins["Unhedged", manager], margins["Hedged", manager])
    print(comparison.explanation())
    print(f"{len(comparison.records())} rows by position, {len(comparison.item_records())} by item")
    for row in comparison.item_records().to_records():
        if max(abs(row["initial"]), abs(row["maintenance"])) >= 0.005:
            print(f"  {row['item']}: initial {row['initial']:.2f}, maintenance {row['maintenance']:.2f}")

# --- 3. Against a dated snapshot -------------------------------------------------
for (name, manager), item, initial_margin, maintenance_margin, initial, maintenance in [
    (("Unhedged", "1"), "perpetual", 10_600.0, 13_400.0, -7_200.0, -4_800.0),
    (("Hedged", "1"), "perpetual", 7_100.0, 9_900.0, -7_200.0, -4_800.0),
    (("Unhedged", "2"), "worst_loss", 400.0, 5_200.0, -16_500.0, -12_800.0),
    (("Hedged", "2"), "worst_loss", 10_080.0, 12_580.0, -7_000.0, -5_500.0),
]:
    snapshot = risk.MarginSnapshot(
        name,
        as_of=now,
        settlement="USDC",
        initial_margin=initial_margin,
        maintenance_margin=maintenance_margin,
        figures=[risk.SnapshotFigure(item, underlying="BTC", initial=initial, maintenance=maintenance)],
    )
    print(risk.compare_to_snapshot(margins[name, manager], snapshot).explanation())

# --- 4. Where each breaches ------------------------------------------------------
still = risk.ShockRange(-0.1, 0.1, steps=1)
for (name, _), margin in margins.items():
    boundary = margin.liquidation_boundary(
        spot=risk.ShockRange(-0.4, 0.4, steps=16), vol=still, collateral=still, tracking=["BTC token"]
    )
    rows = [r for r in boundary.records().to_records() if r["factor"] == "spot"]
    found = ", ".join(f"{r['crossing']} at spot {r['shock']:.4f}" for r in rows) or "no breach within 40%"
    print(f"{name}, {margin.method()}: {found}")

# --- 5. Stressed effects ---------------------------------------------------------
assumed = risk.CloseoutAssumption(
    "BTC", price_spread=0.001, vol_spread=0.02, linear_depth=0.25, option_depth=0.25
)
stressed = margins["Hedged", "2"].stress(
    spot=-0.1,
    vol=-0.2,
    collateral=-0.1,
    confidence=0.4,
    assumptions=[assumed],
    perpetual_fee=0.0005,
    option_fee=0.0003,
    tracking=["BTC token"],
)
for row in stressed.records().to_records():
    print(f"{row['effect']}: initial {row['initial']:.2f}, maintenance {row['maintenance']:.2f}")
print(f"after all: initial {stressed.initial_after():.2f}, maintenance {stressed.maintenance_after():.2f}")

# --- 6. Closing part of a breached account ---------------------------------------
poorer = account("Unhedged", 7_000.0, [])
breached = risk.account_margin(poorer, [risk.ManagerAssignment("Unhedged", "2", first)], [rulebook], as_of=now)
closeout = breached.partial_closeout(
    [risk.PartialClose("BTC", "Long", 0.4)], assumptions=[assumed], perpetual_fee=0.0005
)
print(closeout.explanation())
