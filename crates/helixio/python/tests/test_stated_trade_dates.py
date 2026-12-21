"""Stated dates must reproduce the terms resolved by a template.

A STIR future runs from one IMM date to the next. A three-month tenor
can overshoot the exchange maturity by a day, so the constructor must
also accept the exact contract dates.
"""

import datetime

import pytest

import helixio as hlx

D = datetime.date
REF = D(2026, 1, 1)
TRADE = D(2026, 5, 21)


def _market():
    curve = hlx.curves.DiscountCurve(REF, [(D(2027, 1, 1), 0.97), (D(2031, 1, 1), 0.84),
                                    (D(2037, 1, 1), 0.70)])
    return (
        hlx.MarketContext(REF)
        .with_discount("EUR", curve)
        .with_discount("USD", curve)
        .with_projection("EUR-EURIBOR-3M", curve)
        .with_projection("USD-SOFR", curve)
        # A swap starting on the reference date — a holiday, rolled to the
        # 2nd — fixed its first reset two business days before; publish a
        # short window so the term index finds it on its own lag.
        .with_fixings([("EUR-EURIBOR-3M", REF - datetime.timedelta(days=n), 0.03) for n in range(1, 8)])
    )


def _dates(instrument):
    return dict(instrument.contract_dates())


# --- one arm per product, no sampling -----------------------------------------


def test_a_derived_fra_rebuilds_from_its_own_dates():
    derived = hlx.templates.get("EUR-EURIBOR-3M-FRA").forward_rate_agreement(REF, "6M", notional=1e6, struck_rate=0.03, side="payer")
    d = _dates(derived)
    stated = hlx.templates.get("EUR-EURIBOR-3M-FRA").forward_rate_agreement(**d, notional=1e6, struck_rate=0.03, side="payer")
    m = _market()
    assert stated.npv(m) == derived.npv(m)
    assert _dates(stated) == d


def test_a_derived_future_rebuilds_from_its_own_dates():
    derived = hlx.templates.get("USD-SOFR-3M-FUT").rate_future(REF, contracts=1.0, traded_price=95.5)
    d = _dates(derived)
    stated = hlx.templates.get("USD-SOFR-3M-FUT").rate_future(**d, contracts=1.0, traded_price=95.5)
    m = _market()
    assert stated.npv(m) == derived.npv(m)
    assert _dates(stated) == d


def test_a_derived_zcs_rebuilds_from_its_own_dates():
    derived = hlx.templates.get("EUR-EURIBOR-3M-ZCS").zero_coupon_swap(REF, "5Y", notional=1e6, fixed_rate=0.03, side="payer")
    d = _dates(derived)
    stated = hlx.templates.get("EUR-EURIBOR-3M-ZCS").zero_coupon_swap(**d, notional=1e6, fixed_rate=0.03, side="payer")
    m = _market()
    assert stated.npv(m) == derived.npv(m)
    assert stated.par_rate(m) == derived.par_rate(m)
    assert _dates(stated) == d


def test_a_derived_cds_rebuilds_from_its_own_maturity():
    derived = hlx.products.credit_default_swap(TRADE, "ACME", "USD", "5Y", notional=1e7, coupon=0.01)
    d = _dates(derived)
    stated = hlx.products.credit_default_swap(
        TRADE, "ACME", "USD", maturity=d["maturity"], notional=1e7, coupon=0.01)
    assert _dates(stated) == d
    assert stated.final_payment_date() == derived.final_payment_date()


# --- a stated date is not moved -----------------------------------------------


def test_a_stated_date_is_preserved_and_a_derived_one_is_adjusted():
    """The point of stating: no convention touches what the caller wrote.

    2026-01-03 is a Saturday. A stated form keeps it; the derived form of the
    same product lands on a business day, because that is what deriving means.
    """
    saturday = D(2026, 1, 3)
    assert saturday.weekday() == 5

    stated = hlx.templates.get("EUR-EURIBOR-3M-ZCS").zero_coupon_swap(effective=saturday, maturity=D(2031, 1, 6), notional=1e6, fixed_rate=0.03, side="payer")
    assert _dates(stated)["effective"] == saturday

    derived = hlx.templates.get("EUR-EURIBOR-3M-ZCS").zero_coupon_swap(REF, "5Y", notional=1e6, fixed_rate=0.03, side="payer")
    assert _dates(derived)["effective"].weekday() < 5


# --- the refusals a stated form must keep -------------------------------------


@pytest.mark.parametrize(
    "build",
    [
        lambda: hlx.templates.get("EUR-EURIBOR-3M-ZCS").zero_coupon_swap(effective=D(2031, 1, 6), maturity=D(2026, 1, 6), notional=1e6, fixed_rate=0.03, side="payer"),
        lambda: hlx.templates.get("EUR-EURIBOR-3M-FRA").forward_rate_agreement(accrual_start=D(2026, 10, 6), accrual_end=D(2026, 7, 6), fixing_date=D(2026, 7, 2), notional=1e6, struck_rate=0.03, side="payer"),
        lambda: hlx.templates.get("USD-SOFR-3M-FUT").rate_future(accrual_start=D(2026, 4, 2), accrual_end=D(2026, 1, 2), contracts=1.0, traded_price=95.5),
        lambda: hlx.templates.get("USD-SOFR-DEPO").money_market(D(2026, 4, 1), D(2026, 1, 1), kind="deposit", direction="lend", rate=0.03, notional=1e6),
        lambda: hlx.products.credit_default_swap(
            TRADE, "ACME", "USD", maturity=D(2026, 1, 1), notional=1e7, coupon=0.01),
    ],
    ids=["zcs", "fra", "future", "deposit", "cds"],
)
def test_a_stated_form_refuses_a_contract_that_runs_backwards(build):
    """A hazard **stating** dates creates, so all four stated forms check it.

    A derived form advances a positive tenor and cannot produce an inverted
    pair. Nothing checked this before — including `money_market`, the
    stated form that shipped first — so leaving one of four silent would read as
    deliberate rather than as an oversight.
    """
    with pytest.raises(ValueError) as caught:
        build()
    message = str(caught.value)
    assert "runs forwards" in message, message
    assert "2026" in message, message


@pytest.mark.parametrize(
    "build, refusal",
    [
        (lambda t: t("EUR-EURIBOR-3M-FRA").forward_rate_agreement(
            REF, "6M", accrual_start=D(2026, 7, 6), accrual_end=D(2026, 10, 6),
            fixing_date=D(2026, 7, 2), notional=1e6, struck_rate=0.03, side="payer"), "not both"),
        (lambda t: t("EUR-EURIBOR-3M-FRA").forward_rate_agreement(
            accrual_start=D(2026, 7, 6), accrual_end=D(2026, 10, 6),
            notional=1e6, struck_rate=0.03, side="payer"), "missing fixing_date"),
        (lambda t: t("USD-SOFR-3M-FUT").rate_future(
            REF, accrual_start=D(2026, 6, 17), accrual_end=D(2026, 9, 16),
            contracts=1.0, traded_price=95.5), "not both"),
        (lambda t: t("USD-SOFR-3M-FUT").rate_future(contracts=1.0, traded_price=95.5),
            "takes a trade_date"),
        (lambda t: t("EUR-EURIBOR-3M-ZCS").zero_coupon_swap(
            REF, "5Y", effective=REF, maturity=D(2031, 1, 6),
            notional=1e6, fixed_rate=0.03, side="payer"), "not both"),
        (lambda t: hlx.products.credit_default_swap(
            TRADE, "ACME", "USD", "5Y", maturity=D(2031, 12, 20),
            notional=1e7, coupon=0.01), "not both"),
        (lambda t: hlx.products.credit_default_swap(
            TRADE, "ACME", "USD", notional=1e7, coupon=0.01), "tenor or the stated maturity"),
    ],
    ids=["fra-both", "fra-partial", "future-both", "future-neither", "zcs-both", "cds-both", "cds-neither"],
)
def test_a_verb_refuses_both_forms_or_half_a_stated_one(build, refusal):
    with pytest.raises(ValueError, match=refusal):
        build(hlx.templates.get)


# --- no core constructor is reachable only through a derivation ---------------


def test_every_product_with_a_stated_core_form_reaches_python():
    """Enumerated against `contract_dates`, which lists what a stated form takes.

    A product that resolved dates but exposes no stated entry point would be
    reachable only by deriving. The listing is
    empty exactly where there is no stated form.
    """
    both_ways = {
        "ForwardRateAgreement": (
            hlx.templates.get("EUR-EURIBOR-3M-FRA").forward_rate_agreement(REF, "6M", notional=1e6, struck_rate=0.03, side="payer"),
            hlx.templates.get("EUR-EURIBOR-3M-FRA").forward_rate_agreement,
        ),
        "RateFuture": (
            hlx.templates.get("USD-SOFR-3M-FUT").rate_future(REF, contracts=1.0, traded_price=95.5),
            hlx.templates.get("USD-SOFR-3M-FUT").rate_future,
        ),
        "ZeroCouponSwap": (
            hlx.templates.get("EUR-EURIBOR-3M-ZCS").zero_coupon_swap(REF, "5Y", notional=1e6, fixed_rate=0.03, side="payer"),
            hlx.templates.get("EUR-EURIBOR-3M-ZCS").zero_coupon_swap,
        ),
        "CreditDefaultSwap": (
            hlx.products.credit_default_swap(TRADE, "ACME", "USD", "5Y", notional=1e7, coupon=0.01),
            hlx.products.credit_default_swap,
        ),
        "OvernightIndexedSwap": (
            hlx.templates.get("USD-SOFR-OIS").vanilla_swap(REF, "5Y", fixed_rate=0.03, notional=1e6, side="receiver"),
            hlx.templates.get("USD-SOFR-OIS").vanilla_swap,
        ),
        "MoneyMarket": (
            hlx.templates.get("USD-SOFR-DEPO").money_market(REF, D(2026, 4, 1), kind="deposit", direction="lend", rate=0.03, notional=1e6),
            hlx.templates.get("USD-SOFR-DEPO").money_market,
        ),
    }
    for product, (derived, stated_entry) in both_ways.items():
        assert derived.contract_dates(), f"{product} resolves no contract dates"
        assert callable(stated_entry), f"{product} has no stated entry point"


def test_a_tenor_swap_rebuilds_from_its_own_dates():
    """A swap quoted by tenor reports the unadjusted dates its schedule was
    generated from, and the dated form rebuilds it to the same value. The
    adjusted accrual dates would not promise that: a rolled termination can
    generate a stub."""
    sofr = hlx.templates.get("USD-SOFR-OIS")
    derived = sofr.vanilla_swap(REF, "5Y", fixed_rate=0.03, notional=1e6, side="receiver")
    d = _dates(derived)
    assert set(d) == {"effective", "termination"}
    stated = sofr.vanilla_swap(effective=d["effective"], termination=d["termination"], fixed_rate=0.03, notional=1e6, side="receiver")
    m = _market()
    assert stated.npv(m) == derived.npv(m)
    assert _dates(stated) == d
    free = hlx.products.vanilla_swap(
        "USD", d["effective"], d["termination"], fixed_rate=0.03, index="USD-SOFR", notional=1e6, side="receiver"
    )
    assert free.npv(m) == derived.npv(m)


def test_a_swap_assembled_from_legs_states_no_dates():
    """Legs carry adjusted accrual dates only; nothing states the schedule's
    inputs, so the listing stays empty rather than inventing them."""
    swap = hlx.products.vanilla_swap(
        "USD", REF, D(2031, 1, 5), fixed_rate=0.03, index="USD-SOFR", notional=1e6, side="receiver"
    )
    fixed, floating = swap.legs()
    assert hlx.products.swap_from_legs(fixed, floating).contract_dates() == []


# --- 6: the cases the derived forms could not express ---------------------------


def test_a_stir_future_runs_imm_date_to_imm_date_when_stated():
    """The June 2026 SOFR 3M contract accrues from the June IMM date to the
    September one: 91 days. Derived from its start and a three-month tenor it
    runs a day longer; stated, it is the exchange's window to the day."""
    start, end = hlx.dates.imm_code_to_dates("JUN26")
    assert (start, end) == (D(2026, 6, 17), D(2026, 9, 16))

    stated = hlx.templates.get("USD-SOFR-3M-FUT").rate_future(accrual_start=start, accrual_end=end, contracts=1.0, traded_price=95.5)
    d = _dates(stated)
    assert (d["accrual_start"], d["accrual_end"]) == (start, end)
    assert (d["accrual_end"] - d["accrual_start"]).days == 91

    # The derived form still ends a day later: the IMM rule is unchanged, and
    # what the stated form adds is the ability to say otherwise.
    derived = _dates(hlx.templates.get("USD-SOFR-3M-FUT").rate_future(D(2026, 6, 17), contracts=1.0, traded_price=95.5))
    assert (derived["accrual_end"] - derived["accrual_start"]).days == 92


def test_an_off_cycle_cds_runs_to_its_stated_maturity():
    """18 months is not a whole-year tenor, so it was inexpressible."""
    maturity = D(2027, 12, 20)
    cds = hlx.products.credit_default_swap(TRADE, "ACME", "USD", maturity=maturity, notional=1e7, coupon=0.01)
    assert _dates(cds)["maturity"] == maturity
    # The premium schedule runs to the stated maturity, not to a rolled one.
    premium = cds.legs()[0].coupons()
    assert premium[-1].accrual_end() == maturity
    assert premium[-1].payment_date() == maturity
    # And it is not what any whole-year tenor would have produced.
    for years in (1, 2):
        rolled = _dates(hlx.products.credit_default_swap(TRADE, "ACME", "USD", f"{years}Y", notional=1e7, coupon=0.01))
        assert rolled["maturity"] != maturity

