"""European options on two synthetic USD prices, one Act/365F year.

Both prices fix together and cash settles at expiry. Staggered observations
are unsupported. Each unit is one share or one foreign currency unit quoted
in USD. An FX quote uses the same named spot store and its foreign rate as
yield_rate. No conversion, FX curve lookup or quanto adjustment occurs.
Historical settlement reads EQ-<name> prints. PV is zero from expiry.

Run from examples/python with python -m equity.basket_option.
Rust twin: cargo run -p helixio-examples --example equity-basket_option
"""

import datetime as dt

import helixio as hlx

# --- 1. Build the USD market ---
today, expiry = dt.date(2026, 1, 1), dt.date(2027, 1, 1)
market = (hlx.MarketContext(today)
          .with_discount("USD", hlx.curves.DiscountCurve(today, [(expiry, 1.)]))
          .with_equity_spot("A", 100.).with_equity_spot("B", 95.))
assets = [
    dict(name="A", currency="USD", weight=1., volatility=.20, yield_rate=0.),
    dict(name="B", currency="USD", weight=1., volatility=.30, yield_rate=0.),
]

# --- 2. Price the six calls in dollars ---
# The correlation call pays (B - 97)+ if A > 100.
for payoff, strike in [
    ("basket", 195.), ("best_of", 100.), ("worst_of", 100.),
    ("spread", 5.), ("exchange", 0.), ("correlation", 97.),
]:
    option = hlx.products.basket_option(
        assets, "USD", expiry=expiry, kind=hlx.products.OptionKind.Call, strike=strike, payoff=payoff,
        correlations=[[1., .4], [.4, 1.]], trigger=100. if payoff == "correlation" else None,
    )
    print(f"{payoff} {option.npv(market):.6f}")
