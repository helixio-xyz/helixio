"""A cancellable SOFR swap on the Hull-White lattice, in six steps.

What it is
    A callable (cancellable) swap is a swap one side may terminate, at no
    cost, on a set of dates. Corporates pay fixed on one to hedge a loan they
    may prepay; issuers receive fixed on one to swap a callable bond back to
    floating, so the swap dies when the bond is called. Cancelling a swap is
    entering the reversed swap from that date, so the cancellation right is a
    Bermudan swaption on the same dates, struck at the swap's own fixed rate.

Convention
    The swap is USD-SOFR-OIS: annual fixed on Act/360 against compounded
    SOFR, spot two New York business days after trade. This one is six years,
    non-call two: cancellable on notice two business days before each
    anniversary from the second to the fifth. The right has no quoted vol of
    its own, so it is priced as a Bermudan on the one-factor Hull-White
    lattice the market carries.

What it shows
    1. a USD market marked from the close, with Hull-White pinned;
    2. the holder's right: paying fixed, the swap plus a bought receiver
       Bermudan, rebuilt by hand;
    3. the counterparty's right: the swap less a sold payer Bermudan;
    4. a right is never worth less than nothing, to either side;
    5. striking the cancellable at zero cost: the payer pays above the
       plain swap's par rate for the right to walk away;
    6. more short-rate vol makes the holder's right worth more.

Market
    `USD_SOFR_CLOSE` (made-up par closes) from the shared `market` module. The
    Hull-White parameters below are made-up data for illustration, not a
    market record or a calibration; so are the trade terms.

Run (from examples/python)
    python -m rates.callable_swap
    cargo run -p helixio-examples --example rates-callable_swap
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: Hull-White one-factor
# parameters (mean reversion, short-rate vol).
HW_MEAN_REVERSION, HW_SIGMA = 0.03, 0.0095

NOTIONAL = 40e6
RATE = 0.0385
# Non-call two: notice two business days before the 2nd to 5th anniversaries
# of the swap's 4 November 2026 start.
CANCEL_DATES = [dt.date(2028, 11, 2), dt.date(2029, 11, 1), dt.date(2030, 10, 31), dt.date(2031, 10, 31)]


def swap(side, rate=RATE):
    """A six-year SOFR swap from spot at `rate`."""
    return (
        hlx.templates.get("USD-SOFR-OIS")
        .swap(MARKET_DATE)
        .with_maturity("6Y")
        .with_notional(NOTIONAL)
        .with_fixed_rate(rate)
        .with_side(side)
        .build()
    )


def callable_payer(by, rate=RATE):
    """The payer swap at `rate`, cancellable on CANCEL_DATES by `by`."""
    return hlx.products.callable_swap(swap(hlx.products.Side.Payer, rate), CANCEL_DATES, callable_by=by)


def right(kind):
    """The cancellation right as a Bermudan on the same swap and dates, struck
    at the swap's own rate."""
    return hlx.products.bermudan_swaption(swap(kind), CANCEL_DATES, strike=RATE, side=kind)


# --- 1. Mark the market and pin the model --------------------------------------
# The SOFR curve values the swap; Hull-White values the right to cancel it. A
# real desk calibrates the model to the co-terminal European swaptions that
# hedge this right; here the parameters are simply pinned.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_hull_white("USD", HW_MEAN_REVERSION, HW_SIGMA)
)
plain = swap(hlx.products.Side.Payer).npv(market)
print(f"six-year payer at {RATE:.2%}: {plain:,.2f} (par {swap(hlx.products.Side.Payer).par_rate(market):.5%})")

# --- 2. The holder's right ---------------------------------------------------------
# Paying fixed, the holder cancels when rates have fallen: the swap is then a
# liability and walking away from it is entering a receiver swap from that
# date. So the right is a receiver Bermudan, bought, and the cancellable swap
# is the plain swap plus it.
holder = callable_payer(hlx.products.CallableBy.Holder).npv(market)
holder_by_hand = plain + right(hlx.products.Side.Receiver).npv(market)
print(f"holder cancellable {holder:,.2f}   swap + receiver Bermudan {holder_by_hand:,.2f}")
assert abs(holder - holder_by_hand) < 1e-6, "cancellable = swap + bought receiver Bermudan"

# --- 3. The counterparty's right ---------------------------------------------------
# Sold to the counterparty, the right is theirs. They receive fixed, so they
# cancel when rates have risen, which is entering a payer swap: the holder is
# short a payer Bermudan.
sold = callable_payer(hlx.products.CallableBy.Counterparty).npv(market)
sold_by_hand = plain - right(hlx.products.Side.Payer).npv(market)
print(f"counterparty cancellable {sold:,.2f}   swap - payer Bermudan {sold_by_hand:,.2f}")
assert abs(sold - sold_by_hand) < 1e-6, "cancellable = swap - sold payer Bermudan"

# --- 4. A right is worth something --------------------------------------------
# Owning the right can only help the owner, so the holder's cancellable is
# worth at least the plain swap and the one sold to the counterparty at most.
print(f"holder's right {holder - plain:,.2f}; counterparty's right {plain - sold:,.2f}")
assert holder > plain > sold

# --- 5. Strike the cancellable at zero cost ---------------------------------------
# A client who wants the right to cancel pays for it in the fixed rate. The
# zero-cost rate is the one at which the holder's cancellable is worth
# nothing; bisection finds it, since a higher rate always costs a payer.
# It sits above the plain swap's par rate: the gap is the right's running
# premium, in rate.
par = swap(hlx.products.Side.Payer).par_rate(market)
low, high = par, par + 0.0100
for _ in range(40):
    mid = 0.5 * (low + high)
    if callable_payer(hlx.products.CallableBy.Holder, mid).npv(market) > 0.0:
        low = mid
    else:
        high = mid
breakeven = callable_payer(hlx.products.CallableBy.Holder).par_rate(market)
assert abs(breakeven - 0.5 * (low + high)) < 1e-9
print(f"zero-cost cancellable rate {breakeven:.5%}, {1e4 * (breakeven - par):.1f}bp over par")
assert abs(callable_payer(hlx.products.CallableBy.Holder, breakeven).npv(market)) < 1.0
assert breakeven > par, "the right to cancel costs a payer extra fixed"

# --- 6. Short-rate vol --------------------------------------------------------------
# The right is an option, so it gains from vol: with a wider Hull-White
# sigma the holder's cancellable is worth more, the plain swap the same.
wider = market.with_hull_white("USD", HW_MEAN_REVERSION, HW_SIGMA + 0.0015)
print(f"sigma +15bp: holder cancellable {holder:,.2f} -> {callable_payer(hlx.products.CallableBy.Holder).npv(wider):,.2f}")
assert callable_payer(hlx.products.CallableBy.Holder).npv(wider) > holder
assert abs(swap(hlx.products.Side.Payer).npv(wider) - plain) < 1e-6, "the model does not touch the swap"

# Who cancels, and when? The holder's right goes when rates have fallen, the
# counterparty's when they have risen. Probabilities are undiscounted, under
# the model's risk-neutral measure.
for by in (hlx.products.CallableBy.Holder, hlx.products.CallableBy.Counterparty):
    when = callable_payer(by).exercise_probabilities(market)
    for row in when.to_records():
        print(f"{row['exercise_date']} cancelled by {row['exercised_by']}: {row['first_exercise_probability']:.6f}")
    print(f"never cancelled {when['never_exercised_probability'][0]:.6f}")
