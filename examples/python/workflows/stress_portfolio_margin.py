"""Margining options, a perpetual and collateral together, in four steps.

What it is
    The initial and maintenance margin of an account under a grid of joint spot
    and volatility shocks, and which shock is the worst.

Convention
    Margin is the account's value less a requirement, so it is positive while
    the account is covered. Losses are negative. Shocks and rates are decimals.

What it shows
    1. a short put on its own, and the same put hedged with a perpetual;
    2. what the hedge offsets, and how concentrated the risk is;
    3. a feed losing confidence, which moves initial margin and leaves
       maintenance margin as it was;
    4. two stresses of the caller's own, which are no part of the margin: the
       collateral parting from its underlying, and the cost of closing out.

Limitations
    Linear perpetuals and cash-settled options only. The caller supplies the
    rules in force, prices, volatilities and confidences. Open orders and
    liquidation are not worked out.

Market
    Made-up prices. The rules are Derive's published BTC parameters as read on
    2026-12-28, https://docs.derive.xyz/portfolio-margin-parameters, and may
    have changed since.

Run (from examples/python)
    python -m workflows.stress_portfolio_margin
    cargo run -p helixio-examples --example workflows-stress_portfolio_margin
"""

import datetime as dt
import math

from helixio import products, risk

now = dt.datetime(2026, 12, 28, 8, tzinfo=dt.timezone.utc)

# --- The rules -------------------------------------------------------------------
tail = [
    (-0.66, 0.122624),
    (-0.33, 0.245),
    (0.5, 0.161741),
    (1.0, 0.080871),
    (2.0, 0.020218),
    (3.0, 0.008976),
    (4.0, 0.005044),
    (5.0, 0.003228),
]
rules = risk.UnderlyingMarginRules(
    scenarios=risk.MarginScenario.grid(0.035, 4)
    + [risk.MarginScenario(spot, risk.MarginVolShock.Up, dampening=dampening) for spot, dampening in tail],
    vol_shock=risk.VolShockRules(
        up=0.40,
        down=0.25,
        short_term_power=0.3,
        long_term_power=0.13,
        min_days=1.0,
        min_vol_up=0.5,
        # The source's worked example floors down shocks too. Its parameter table
        # floors up shocks only, which is min_vol_down=0.0.
        min_vol_down=0.5,
    ),
    skew=risk.SkewRules(
        linear_cap=0.25,
        linear_cap_slope=-0.1,
        abs_cap=0.25,
        abs_cap_slope=-0.1,
        min_width=0.01,
        width_scale=4.0,
        width_vol=0.6,
    ),
    forward=risk.ForwardRules(up=0.035, down=-0.035, add_factor=0.5, mult_factor=2.0),
    discount=risk.OptionDiscountRules(long_factor=0.98, long_rate=0.1, short_factor=1.02, short_rate=0.1),
    loss_factor=risk.MarginRate(initial=1.0, maintenance=0.8),
    perpetual_rate=risk.MarginRate(initial=0.015, maintenance=0.0075),
    short_option_rate=risk.MarginRate(initial=0.0025, maintenance=0.0015),
)
account_rules = risk.AccountMarginRules(
    confidence_threshold=0.55, confidence_scale=0.4, peg_threshold=0.99, peg_factor=4.0
)

# --- 1. Hedged and unhedged ------------------------------------------------------
# Short one put, against 20,000 of cash and half a coin of a BTC token.
put = risk.MarginOption(
    "Short put",
    products.ListedOption(
        "BTC",
        quote="USDC",
        strike=95_000.0,
        expiry=now + dt.timedelta(days=30),
        kind=products.OptionKind.Put,
    ),
    -1.0,
    forward=100_500.0,
    vol=0.55,
    discount=math.exp(-0.05 * 30.0 / 365.0),
)
token = risk.MarginCollateral(
    "BTC token", 0.5, price=100_000.0, haircut=risk.MarginRate(initial=0.14, maintenance=0.126)
)
contract = products.LinearPerpetual("BTC", quote="USDC", settlement="USDC")
hedge = risk.MarginPerpetual("Hedge", contract, -0.8, price=100_000.0)


def account(perpetuals: list[risk.MarginPerpetual], spot_confidence: float) -> risk.MarginAccount:
    bucket = risk.MarginBucket(
        "BTC",
        spot=100_000.0,
        spot_confidence=spot_confidence,
        rules=rules,
        options=[put],
        perpetuals=perpetuals,
        collateral=[token],
    )
    return risk.MarginAccount("USDC", cash=20_000.0, buckets=[bucket], rules=account_rules)


for name, held in [("unhedged", account([], 1.0)), ("hedged", account([hedge], 1.0))]:
    margin = risk.portfolio_margin(held, as_of=now)
    worst = margin.bucket_records().to_records()[0]
    print(f"{name}: value {margin.mark_to_market:.2f}, worst loss {worst['worst_loss']:.2f} in shock {worst['shock']}")
    print(f"  initial margin {margin.initial_margin:.2f}, maintenance margin {margin.maintenance_margin:.2f}")

# --- 2. What the hedge offsets ---------------------------------------------------
margin = risk.portfolio_margin(account([hedge], 1.0), as_of=now)
print(f"{len(margin.position_records())} positions in {len(margin.bucket_records())} bucket")
for row in margin.position_records().to_records():
    print(f"{row['position']}: alone {row['standalone_loss']:.2f}, in the worst shock {row['worst_pnl']:.2f}")
bucket = margin.bucket_records().to_records()[0]
print(f"offset {bucket['hedge_offset']:.2f}, concentration {bucket['concentration']:.4f}")

# --- 3. A feed loses confidence --------------------------------------------------
doubtful = risk.portfolio_margin(account([hedge], 0.5), as_of=now)
print(f"initial margin moves {doubtful.initial_margin - margin.initial_margin:.2f}")
print(f"maintenance margin moves {doubtful.maintenance_margin - margin.maintenance_margin:.2f}")

# --- 4. Beyond the margin rules --------------------------------------------------
held = account([hedge], 1.0)
parting = risk.UnderlyingStress("BTC", spot_shock=-0.3, vol_shock=0.5, collateral_basis=-0.05)
stress = risk.stress_margin_account(held, [parting], as_of=now)
print(f"joint stress {stress.total():.2f}, value after it {stress.stressed_value():.2f}")
assumed = risk.CloseoutAssumption(
    "BTC", price_spread=0.0005, vol_spread=0.02, linear_depth=0.5, option_depth=0.25
)
print(f"cost of closing out {risk.closeout_cost(held, [assumed], as_of=now).total():.2f}")
