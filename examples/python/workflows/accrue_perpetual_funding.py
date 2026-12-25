"""Working out the funding of a perpetual future, in four steps.

What it is
    A funding rate from impact prices under rules the caller states, then what a
    position that trades during the window accrues and is paid.

Convention
    Rates are decimals per hour, positive when a long position pays. Amounts are
    positive when received. An event at the start is in the window; one at the
    end is not.

What it shows
    1. an hourly rate from a premium, a bounded interest part and caps;
    2. funding accrued as the size and the rate change, paid at one time;
    3. the same position paid on the size held at each hour instead;
    4. the payments as the funding line of the intraday P&L.

Limitations
    Linear perpetuals only. The caller supplies the rules, prices and payment
    times, and averages the premium where the rules say so.

Market
    Made-up data for illustration.

Run (from examples/python)
    python -m workflows.accrue_perpetual_funding
    cargo run -p helixio-examples --example workflows-accrue_perpetual_funding
"""

import datetime as dt

from helixio import products, risk

start = dt.datetime(2026, 12, 23, 9, tzinfo=dt.timezone.utc)
end = dt.datetime(2026, 12, 23, 12, tzinfo=dt.timezone.utc)


def after(minutes: int) -> dt.datetime:
    return start + dt.timedelta(minutes=minutes)


# --- 1. The rate -----------------------------------------------------------------
# A premium is paid away over 8 hours. Interest of 0.01% per 8 hours moves the
# rate by at most 0.05% per 8 hours, and the hourly rate is capped at 0.1%.
policy = risk.FundingPolicy(
    convergence_hours=8.0,
    interest_rate=0.0001 / 8.0,
    interest_bound=0.0005 / 8.0,
    min_rate=-0.001,
    max_rate=0.001,
)
quotes = [(0, 5_010.0, 5_012.0, 5_000.0), (60, 4_999.0, 5_001.0, 5_000.0), (120, 4_890.0, 4_900.0, 5_000.0)]
rates = []
for minutes, impact_bid, impact_ask, price in quotes:
    premium = risk.funding_premium(impact_bid, impact_ask, price)
    hourly = policy.hourly_rate(premium)
    rates.append(risk.FundingRate(after(minutes), hourly, price))
    print(f"premium {premium * 100:.2f}%, hourly rate {hourly * 100:.5f}%")

# --- 2. Accrued while held -------------------------------------------------------
# Long 10, 4 of them sold after 90 minutes. Paid once, after two hours.
contract = products.LinearPerpetual("Share index", quote="USD", settlement="USD")
sale = risk.PositionFill(after(90), -4.0, 5_000.0)
activity = risk.PositionActivity(
    "Share index", contract, opening_quantity=10.0, closing_quantity=6.0, fills=[sale]
)
accrual = risk.accrue_funding(
    activity, start, end, rates=rates, max_rate_age=dt.timedelta(hours=1), settlements=[after(120)]
)
rows = accrual.records().to_dict()
print(f"{len(accrual.records())} stretches with one size and one rate")
for i, quantity in enumerate(rows["quantity"]):
    print(f"held {quantity:.0f} from {rows['start'][i]} to {rows['end'][i]}: {rows['amount'][i]:.4f}")
print(f"paid {accrual.paid():.4f}, still accrued {accrual.closing_accrued:.4f} {accrual.settlement}")

# --- 3. Paid on the size at each hour --------------------------------------------
hourly_payments = risk.periodic_funding(activity, rates[1:], start, end, period_hours=1.0)
print("paid by the hour: " + ", ".join(f"{p.amount:.4f}" for p in hourly_payments))

# --- 4. In the P&L ---------------------------------------------------------------
held = risk.PositionActivity(
    "Share index",
    contract,
    opening_quantity=10.0,
    closing_quantity=6.0,
    opening_mark=risk.MarkPrice(start, 5_000.0),
    closing_mark=risk.MarkPrice(end, 5_000.0),
    fills=[sale],
    funding=accrual.payments,
)
report = risk.explain_intraday_pnl([held], start, end, max_mark_age=dt.timedelta(minutes=1))
print(f"funding in the P&L {report.records().to_dict()['funding'][0]:.4f}")
