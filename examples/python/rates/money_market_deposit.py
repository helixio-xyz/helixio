"""A USD money-market deposit at the 2 November 2026 close, in five steps.

What it is
    The simplest rates product: lend cash today, receive it back with simple
    interest at maturity. Deposits fund the front end of every bank's book,
    and the shortest one quoted is the first calibration instrument of the USD curve, so the
    curve must give it back exactly.

Convention
    USD SOFR deposit (the `USD-SOFR-DEPO` template): starts on the trade date
    (no spot lag for overnight-linked cash), Act/360 simple interest, one
    payment of principal plus interest at maturity. The lender's value is the
    discounted repayment less the principal handed over today.

What it shows
    1. the USD close read off every segment, the overnight deposit first;
    2. an overnight deposit from today reprices its own quote;
    3. a three-month loan: its fair rate, the borrower as the lender's
       mirror, and zero value at the fair rate;
    4. the value and the fair rate by hand from two discount factors;
    5. risk lands on the calibration instruments the loan spans and nowhere past them.

Market
    `USD_SOFR_LADDER` (made-up deposit, policy-meeting, futures and swap
    closes) and `USD_SOFR_PRINTS` (synthetic) from the
    shared `market` module.

Run (from examples/python)
    python -m rates.money_market_deposit
    cargo run -p helixio-examples --example rates-money_market_deposit
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_LADDER, USD_SOFR_PRINTS

# Lend 20 million dollars from today to Tuesday 2 February 2027 at 3.90%.
MATURITY, NOTIONAL, RATE = dt.date(2027, 2, 2), 20e6, 0.0390

# --- 1. Mark the curve from every segment --------------------------------------
# The ladder quotes the short end in the instruments that trade there: an
# overnight deposit at the last SOFR print, an OIS over the window the
# 9 December policy meeting opens, three SOFR futures, then swaps. The recipe
# solves one curve through them, each calibration instrument pinning the curve up to its own end
# date.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_LADDER)
)
print("curves:", [e for e in market.contents() if e[0] != "fixing"])

# --- 2. The overnight deposit reprices its quote -------------------------------
# An overnight deposit from today to Tuesday 3 November is the curve's first
# calibration instrument, so its fair rate is the quote the curve was solved to hit.
depos = hlx.templates.get("USD-SOFR-DEPO")
night = depos.money_market(MARKET_DATE, dt.date(2026, 11, 3), kind=hlx.products.MoneyMarketKind.Deposit, direction=hlx.products.MoneyMarketDirection.Lend, rate=0.0, notional=NOTIONAL)
print("1D:", night.contract_dates(), f"fair {night.par_rate(market):.5%}")
assert abs(night.par_rate(market) - USD_SOFR_LADDER["USD-SOFR-DEPO"]["1D"]) < 1e-12

# --- 3. A three-month loan ----------------------------------------------------
# The fair rate is the one at which the repayment, discounted, is worth exactly
# the cash lent. The curve prices a cut at the December meeting, so three
# months of cash earns less than a night of it does, and lending at 3.90% beats
# the fair rate. The borrower holds the same deposit from the other side.
lent = depos.money_market(MARKET_DATE, MATURITY, kind=hlx.products.MoneyMarketKind.Deposit, direction=hlx.products.MoneyMarketDirection.Lend, rate=RATE, notional=NOTIONAL)
borrowed = depos.money_market(MARKET_DATE, MATURITY, kind=hlx.products.MoneyMarketKind.Deposit, direction=hlx.products.MoneyMarketDirection.Borrow, rate=RATE, notional=NOTIONAL)
fair = lent.par_rate(market)
at_fair = depos.money_market(MARKET_DATE, MATURITY, kind=hlx.products.MoneyMarketKind.Deposit, direction=hlx.products.MoneyMarketDirection.Lend, rate=fair, notional=NOTIONAL)
print(f"fair {fair:.5%}; lend at {RATE:.2%}: {lent.npv(market):,.2f}; borrow: {borrowed.npv(market):,.2f}")
assert (RATE - fair) * lent.npv(market) > 0.0, "lending above the fair rate gains"
assert borrowed.npv(market) == -lent.npv(market)
assert abs(at_fair.npv(market)) < 1e-6

# --- 4. By hand from two discount factors -------------------------------------
# The repayment is N x (1 + r x tau) at maturity, tau = days / 360. Its value
# today is that times the discount factor to maturity, less the principal
# paid today (discount factor one). The fair rate solves for zero value:
# (DF(start) / DF(maturity) - 1) / tau.
curve = market.curve("discount(USD)")
df_start, df_end = curve.discount(MARKET_DATE), curve.discount(MATURITY)
tau = (MATURITY - MARKET_DATE).days / 360
by_hand = NOTIONAL * (1 + RATE * tau) * df_end - NOTIONAL * df_start
fair_by_hand = (df_start / df_end - 1) / tau
print(f"tau {tau:.6f}, DF {df_end:.8f}: value {by_hand:,.2f}, fair {fair_by_hand:.5%}")
assert abs(by_hand - lent.npv(market)) < 1e-6
assert abs(fair_by_hand - fair) < 1e-12

# --- 5. Risk on the calibration instruments it spans --------------------------------------------
# A lender at a fixed rate loses when rates rise: the repayment is discounted
# harder. The par ladder places that loss on the calibration instruments whose quotes shape the
# curve out to 2 February: the overnight deposit, the December meeting and the
# March future: the forward past the meeting's 28 January pillar is flat out
# to the March contract's, and the loan's last days read it. Calibration instruments past those
# three carry nothing. The
# ladder adds up to the par DV01.
book = hlx.Book().add("DEPO-3M", lent, 1.0)
book.attach_market(market)
report = book.report([hlx.risk.rates.PAR_DV01, hlx.risk.rates.PAR_LADDER])
print(report)
rows = report.to_dict()
ladder = [(label, v) for m, label, v in zip(rows["measure"], rows["label"], rows["value"]) if m == "PAR_LADDER"]
par_dv01 = next(v for m, v in zip(rows["measure"], rows["value"]) if m == "PAR_DV01")
assert par_dv01 < 0.0, "a fixed-rate lender loses when rates rise"
assert abs(sum(v for _, v in ladder) - par_dv01) < 1e-6 * abs(par_dv01)
assert all(v == 0.0 for label, v in ladder[3:]), "nothing past the calibration instruments the loan spans"
