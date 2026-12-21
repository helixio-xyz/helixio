"""A catastrophe bond at the 2 November 2026 close: coupons and principal at risk to one event.

What it is
    A catastrophe bond pays a high fixed coupon and returns its principal
    unless a named event (a hurricane, an earthquake) strikes before maturity.
    If it does, part of the principal is written down and every later payment
    is made on the smaller amount. An insurer sponsors the note to pass
    disaster risk to investors, who take it because it has little to do with
    rates or credit.

Convention
    USD-CATASTROPHE: quarterly coupons on Act/360, valued per 100 of face. The
    event arrives as a Poisson process with one constant annual intensity,
    measured on Act/365F from the later of the close and the issue date. Only
    the first event counts: it writes every remaining payment, coupons and
    principal alike, down by the loss fraction. A payment due after t years is
    therefore expected to pay 1 - L (1 - exp(-lambda t)) of its amount, and the
    value is those expected payments discounted on the SOFR curve.

What it shows
    1. a USD market marked from the close;
    2. a three-year catastrophe bond and its dates;
    3. with no event risk, or no loss, the note is the plain fixed-rate bond;
    4. the value by hand: each payment, its expected fraction, its discount
       factor;
    5. frequency and severity: the value falls as the intensity rises, a
       certain event leaves 1 - L of the plain bond, and the expected loss is
       proportional to the loss fraction.

Limitations
    The event is one constant intensity with one fixed loss fraction: there
    is no seasonality, no attachment and exhaustion layer, and no second
    event. The note is untriggered at the close and carries no issuer credit
    risk. It writes no cashflow records, so step 4 takes the payments from the
    plain bond.

Market
    `USD_SOFR_CLOSE` (made-up SOFR OIS par closes) from the shared `market`
    module. The note, its intensity and its loss fraction are made-up data for
    illustration, not a market record.

Run (from examples/python)
    python -m bonds.catastrophe_bond
    cargo run -p helixio-examples --example bonds-catastrophe_bond
"""

import datetime as dt
import math

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: a three-year 9.00% note
# issued at the close, exposed to an event expected about once in 33 years
# (intensity 3% a year) that would write 60% of what remains off.
ISSUE = MARKET_DATE
MATURITY = dt.date(2029, 11, 2)
COUPON = 0.09
INTENSITY, LOSS = 0.03, 0.6


def cat_bond(intensity=INTENSITY, loss=LOSS):
    """The 9.00% note under an event of `intensity` a year writing off `loss`."""
    return hlx.templates.get("USD-CATASTROPHE").catastrophe_bond(
        ISSUE, MATURITY, coupon=COUPON, intensity=intensity, loss_fraction=loss
    )


# --- 1. Mark the USD market ----------------------------------------------------
# The note pays dollars, so its expected payments are discounted on the SOFR
# curve the USD recipe builds from the close. The event itself is not market
# data: its intensity and loss are terms of the trade, set by the modelling
# agent's analysis when the note is issued.
market = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_CLOSE)
print("market holds:", market.contents())
assert ("discount", "USD") in market.contents()

# --- 2. Book the catastrophe bond ----------------------------------------------
# The template supplies the quarterly Act/360 coupon schedule; the trade
# supplies the dates, the coupon and the event terms. The value is per 100 of
# face. A 9% coupon on a curve near 3.8% prices well above par even after the
# expected loss: the coupon is the investor's pay for standing in the way of
# the event.
bond = cat_bond()
dates = dict(bond.contract_dates())
value = bond.npv(market)
print(f"issue {dates['issue']}  maturity {dates['maturity']}")
print(f"catastrophe bond at {INTENSITY:.2%} intensity, {LOSS:.0%} loss: {value:.6f}")
assert (dates["issue"], dates["maturity"]) == (ISSUE, MATURITY)
assert value > 0.0

# --- 3. No event, no loss ------------------------------------------------------
# Take the event away (zero intensity), or let it cost nothing (zero loss), and
# what is left is a plain quarterly fixed-rate bond on the same curve. The
# difference between that bond and the note is the expected loss: what the
# event risk takes out of the price.
plain = hlx.products.fixed_rate_bond(
    "USD", ISSUE, MATURITY, coupon=COUPON, frequency=hlx.dates.Frequency.Quarterly, day_count=hlx.dates.DayCountFraction.Act360
)
riskless = plain.npv(market)
expected_loss = riskless - value
print(f"plain bond {riskless:.6f}; expected loss {expected_loss:.6f}")
assert abs(cat_bond(intensity=0.0).npv(market) - riskless) < 1e-9, "no event: the plain bond"
assert abs(cat_bond(loss=0.0).npv(market) - riskless) < 1e-9, "no loss: the plain bond"
assert expected_loss > 0.0, "event risk costs value"

# --- 4. The value by hand ------------------------------------------------------
# No event by time t has probability exp(-lambda t). A payment due then is paid
# in full with that probability and at 1 - L otherwise, so it is expected to
# pay 1 - L (1 - exp(-lambda t)) of its amount. Sum each expected payment times
# its discount factor.
flows = plain.flows(MARKET_DATE).to_dict()
by_hand = 0.0
for paid, amount in zip(flows["payment_date"], flows["amount"]):
    years = (paid - MARKET_DATE).days / 365.0
    remaining = 1.0 - LOSS * (1.0 - math.exp(-INTENSITY * years))
    by_hand += amount * remaining * market.discount_factor("USD", paid)
print(f"{len(flows['amount'])} payments by hand {by_hand:.6f}; the note {value:.6f}")
assert abs(by_hand - value) < 1e-9, "the note is its expected payments, discounted"

# --- 5. Frequency and severity -------------------------------------------------
# A more frequent event is likelier to have struck before each payment, so the
# value falls as the intensity rises. Its floor is an event that is certain to
# strike at once: every payment is then made on 1 - L of face, and the note is
# that fraction of the plain bond. The loss fraction scales the expected loss
# in proportion, so a total write-off loses 1 / L times as much as this note.
ladder = [cat_bond(intensity=lam).npv(market) for lam in (0.0, 0.01, 0.03, 0.10, 0.30)]
print("value at 0%, 1%, 3%, 10%, 30% intensity:", [f"{v:.4f}" for v in ladder])
assert all(a > b for a, b in zip(ladder, ladder[1:])), "value falls as the intensity rises"
certain = cat_bond(intensity=1000.0).npv(market)
print(f"a certain event {certain:.6f}; (1 - L) x plain bond {(1.0 - LOSS) * riskless:.6f}")
assert abs(certain - (1.0 - LOSS) * riskless) < 1e-9
total_loss = riskless - cat_bond(loss=1.0).npv(market)
print(f"expected loss at a total write-off {total_loss:.6f}")
assert abs(expected_loss - LOSS * total_loss) < 1e-9, "expected loss is proportional to L"
