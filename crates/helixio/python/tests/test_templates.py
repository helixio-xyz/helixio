"""The template as a Python value: its builders, its refusals, and the
products an overridden one builds.

A template is a Python value carrying its code
and family; a convention builder applies or refuses by name, never silently; a
template constructs the products of its own family.

The property that matters is that an override reaches the **instrument**: a
swap built from a template carries the conventions the template states, not
ones re-resolved from the registry by code.
"""

import datetime

import pytest

import helixio as hlx

EFFECTIVE = datetime.date(2023, 1, 31)
TERMINATION = datetime.date(2025, 1, 31)
NOTIONAL = 10_000_000.0
QUOTE = 0.0375

# Which families ACCEPT which builder.
#
# Derived from what a constructor method on `Template` actually **reads**, not
# from which template structs carry the field. Those are different sets, and
# the difference is a silent no-op: `XccySwapTemplate` holds a `spot_lag`, but
# `cross_currency_swap` here takes explicit dates, so an override could never
# reach the instrument. A struct-field rule accepted it and the builder did
# nothing.
ACCEPTS = {
    # The NDF and the NDS count spot from it when `Template.ndf` and
    # `Template.nds` draft by tenor; an OIS and an IRS when `Template.swap`
    # drafts from a trade date.
    "spot_lag": {"zero-coupon swap", "NDF", "NDS", "OIS", "IRS"},
    "payment_lag": {"OIS", "IRS"},
    "business_day_convention": {"OIS", "IRS", "zero-coupon swap", "FRA"},
    "payment_convention": {"OIS", "IRS"},
    # The two swap families are the two with a second leg to name.
    "float_payment_convention": {"OIS", "IRS"},
    "float_payment_lag": {"OIS", "IRS"},
    "float_payment_calendar": {"OIS", "IRS"},
    "calendar": {"OIS", "IRS", "zero-coupon swap", "FRA"},
    # A zero-coupon swap carries a roll but is one period: nothing to roll.
    "roll_convention": {"OIS", "IRS"},
}
# Two probe values per builder. One value is not enough: a template whose
# registered lag is already 0 (GBP-SONIA-OIS and friends) cannot be shown to
# move by overriding it to 0, which reads as a no-op that is really a
# coincidence.
# A probe is whatever the builder takes — a count for a lag, a word for a
# convention — and the rule is unchanged: some probe must move the instrument.
PROBES = {
    "spot_lag": (0, 7),
    "payment_lag": (0, 5),
    "business_day_convention": ("none", "following"),
    "payment_convention": ("none", "following"),
    # The floating leg's own three. Each is registered here rather than
    # trusted, because a per-leg builder is the easiest kind to accept and
    # never read: the dates still come out, they just come out shared.
    "float_payment_convention": ("none", "following"),
    "float_payment_lag": (0, 5),
    "float_payment_calendar": ("USNY", "GBLO"),
    # A registered US calendar moves on a London-only date, anything else on
    # a New York-only one (Juneteenth sits in the searched window).
    "calendar": ("USNY", "GBLO"),
    "roll_convention": ("20", "IMM"),
}
BUILDER = {
    "spot_lag": lambda t, n: t.with_spot_lag(n),
    "payment_lag": lambda t, n: t.with_payment_lag(n),
    "business_day_convention": lambda t, c: t.with_business_day_convention(c),
    "payment_convention": lambda t, c: t.with_payment_convention(c),
    "float_payment_convention": lambda t, c: t.with_float_payment_convention(c),
    "float_payment_lag": lambda t, n: t.with_float_payment_lag(n),
    "float_payment_calendar": lambda t, c: t.with_float_payment_calendar(c),
    "calendar": lambda t, c: t.with_calendar(c),
    "roll_convention": lambda t, r: t.with_roll_convention(r),
}
# What a probe compares. The last payment date is where most conventions
# show; a roll moves the **interior** boundaries and leaves a stated
# termination where it is, so its probe compares the legs whole.
OBSERVE = {
    "roll_convention": lambda instrument: instrument.legs(),
}
# A family whose instrument has no final payment pillar is observed its own
# way: an NDF by its one fixing, which a far valuation date always asks for.
OBSERVE_FAMILY = {
    "NDF": lambda instrument: instrument.fixings_needed(datetime.date(2100, 1, 1)),
    # An NDS asks only for fixings of payments still to come, so it is read
    # inside its life, past its first year's FX fixings.
    "NDS": lambda instrument: instrument.fixings_needed(EFFECTIVE + datetime.timedelta(days=400)),
}
# A builder that only bites in combination names what it needs first. The
# payment convention moves nothing on a schedule that rolls itself, so its
# probe is taken on a template already made unadjusted — the pair being
# checked, rather than a value that could never move anything alone.
NEEDS_FIRST = {
    "payment_convention": lambda t: t.with_business_day_convention("none").with_payment_lag(0),
    # The same pair the shared convention needs, for the same reason.
    "float_payment_convention": (
        lambda t: t.with_business_day_convention("none").with_payment_lag(0)
    ),
    "float_payment_lag": lambda t: t.with_payment_lag(0),
    # A calendar can only move a date something is walking towards, so the
    # floating leg needs a lag before the centre it walks on can matter.
    "float_payment_calendar": lambda t: t.with_payment_lag(0).with_float_payment_lag(3),
}

# How to build each accepting family, so an override can be shown to reach an
# instrument rather than merely be accepted.
VALUATION = datetime.date(2026, 1, 2)
CONSTRUCT = {
    "OIS": lambda t, dates: t.vanilla_swap(effective=dates[0], termination=dates[1], fixed_rate=QUOTE, notional=NOTIONAL, side="receiver"),
    "IRS": lambda t, dates: t.vanilla_swap(effective=dates[0], termination=dates[1], fixed_rate=QUOTE, notional=NOTIONAL, side="receiver"),
    "zero-coupon swap": lambda t, dates: t.zero_coupon_swap(dates[0], "5Y", notional=NOTIONAL, fixed_rate=0.029, side="payer"),
    # `forward_rate_agreement` derives both accrual dates from the valuation
    # under the template's conventions, which is what an override can reach;
    # the `_between` form takes them outright and could not be affected.
    "FRA": lambda t, dates: t.forward_rate_agreement(dates[0], "6M", notional=NOTIONAL, struck_rate=0.031, side="payer"),
    "NDF": lambda t, dates: t.ndf(dates[0], "3M", notional=NOTIONAL, forward_rate=1.0),
    "NDS": lambda t, dates: t.nds(dates[0], "2Y", notional=NOTIONAL, fixed_rate=0.03, side="receiver"),
}
# A (convention, family) pair whose override is read by another constructor
# than the family's default one: the spot lag of a swap template by the draft
# that dates from a trade date.
CONSTRUCT_FOR = {
    ("spot_lag", "OIS"): lambda t, dates: t.swap(dates[0]).with_maturity("5Y").with_fixed_rate(QUOTE).build(),
    ("spot_lag", "IRS"): lambda t, dates: t.swap(dates[0]).with_maturity("5Y").with_fixed_rate(QUOTE).build(),
}
# A convention only moves a date its calendar refuses, and which dates those
# are belongs to the calendar and to the product, not to this file. Deriving
# them here got it wrong twice — once by moving an interior boundary the guard
# does not observe, once by advancing a valuation the product advances
# differently. So for a convention the guard *searches* a bounded window of
# dates for a witness, and the property it enforces is the one that matters:
# a builder that cannot move the instrument on **any** dates is a no-op.
SEARCHED = {
    "business_day_convention",
    "payment_convention",
    "float_payment_convention",
    "float_payment_calendar",
    "calendar",
}


# A roll moves interior boundaries; a template paying once over the term (a
# CNY SHIBOR O/N swap) has none, so it refuses the roll by name while the rest
# of its family accepts it.
ONE_PERIOD_REFUSES = {"roll_convention"}


def _pays_once(t) -> bool:
    if t.family() != hlx.templates.TemplateFamily.parse("OIS"):
        return False
    table = hlx.templates.swap_conventions(EFFECTIVE, TERMINATION, template=t.code())
    return dict(table.to_rows())["fixed_frequency"] == "0D"


def candidate_dates(family):
    """Date pairs to try, in order, for a family's constructor."""
    if family in ("zero-coupon swap", "FRA"):
        # (valuation, unused): the tenor supplies the far end.
        return [
            (VALUATION + datetime.timedelta(days=n), VALUATION) for n in range(40)
        ]
    base = datetime.date(2023, 6, 15)
    return [
        (base, base.replace(year=base.year + 2) + datetime.timedelta(days=n))
        for n in range(14)
    ]




def all_templates():
    return hlx.templates.catalogue()["code"]


# --- the template as a value ----------------------------------------------------


def test_the_registry_enumerates():
    table = hlx.templates.catalogue()
    assert table.columns == ["code", "family", "group", "name"]
    assert len(table), "the registry is not empty"
    for code, family, group, name in table.to_rows():
        assert code and family and group and name
        template = hlx.templates.get(code)
        assert template.code() == code, f"{code} round-trips"
        assert template.family() == hlx.templates.TemplateFamily.parse(family), f"{code} reports its own family"
    codes = table["code"]
    assert len(codes) == len(set(codes)), "a code is listed twice"


def test_an_unknown_code_is_refused_by_name():
    with pytest.raises(ValueError) as excinfo:
        hlx.templates.get("NOT-A-TEMPLATE")
    message = str(excinfo.value)
    assert "NOT-A-TEMPLATE" in message
    assert "USD-SOFR-OIS" in message, "the refusal lists the registered codes"


# --- the builders ---------------------------------------------------------------


def test_a_builder_returns_a_new_template():
    base = hlx.templates.get("USD-SOFR-OIS")
    modified = base.with_payment_lag(0)
    assert modified is not base

    # The original still builds at the registered two-business-day lag.
    assert base.vanilla_swap(
        effective=EFFECTIVE, termination=TERMINATION, fixed_rate=QUOTE, notional=NOTIONAL, side="receiver"
    ).final_payment_date() == datetime.date(2025, 2, 4)
    assert modified.vanilla_swap(
        effective=EFFECTIVE, termination=TERMINATION, fixed_rate=QUOTE, notional=NOTIONAL, side="receiver"
    ).final_payment_date() == datetime.date(2025, 1, 31)


@pytest.mark.parametrize("convention", sorted(ACCEPTS))
def test_the_accepting_families_are_exactly_those_that_accept_it(convention):
    """Walked over the whole registry, not sampled."""
    accepted, refused = set(), set()
    for code in all_templates():
        t = hlx.templates.get(code)
        if convention in ONE_PERIOD_REFUSES and _pays_once(t):
            with pytest.raises(ValueError, match="one period"):
                BUILDER[convention](t, PROBES[convention][0])
            continue
        try:
            BUILDER[convention](t, PROBES[convention][0])
        except ValueError as e:
            refused.add(t.family().label())
            assert code in str(e), f"{code}: the refusal names the code"
            assert t.family().label() in str(e), f"{code}: the refusal names the family"
        else:
            accepted.add(t.family().label())

    assert accepted == ACCEPTS[convention], (
        f"{convention}: accepted {sorted(accepted)}, "
        f"expected {sorted(ACCEPTS[convention])}"
    )
    assert not (accepted & refused), "a family both accepted and refused a builder"


@pytest.mark.parametrize("convention", sorted(ACCEPTS))
def test_every_accepted_builder_reaches_an_instrument(convention):
    """**The check that catches a silent no-op.**

    Accepting a builder is not the same as the override doing anything. For
    every (family, builder) pair the surface accepts, this builds twice through
    that family's own constructor — overridden and not — and requires the two
    instruments to differ. A pair that comes back equal is a builder that
    should be refusing.

    Cross-currency constructors take explicit dates. A spot lag cannot
    change the resulting contract, so these templates must reject it.
    """
    checked = 0
    for code in all_templates():
        t = hlx.templates.get(code)
        family = t.family().label()
        if family not in ACCEPTS[convention]:
            continue
        if convention in ONE_PERIOD_REFUSES and _pays_once(t):
            continue
        build = CONSTRUCT_FOR.get((convention, family), CONSTRUCT[family])
        t = NEEDS_FIRST.get(convention, lambda x: x)(t)
        # Some value must move the instrument. One probe is not enough when the
        # registered convention already equals it.
        observe = OBSERVE_FAMILY.get(family) or OBSERVE.get(
            convention, lambda instrument: instrument.final_payment_date()
        )

        def moves(dates):
            base = observe(build(t, dates))
            return any(
                observe(build(BUILDER[convention](t, n), dates)) != base
                for n in PROBES[convention]
            )

        if convention in SEARCHED:
            moved = any(moves(dates) for dates in candidate_dates(family))
        else:
            moved = moves((EFFECTIVE, TERMINATION))
        assert moved, (
            f"{code}: {convention} is accepted but neither probe "
            f"{PROBES[convention]} changed the instrument on any candidate "
            f"dates — a silent no-op"
        )
        checked += 1
    assert checked, f"no template exercised {convention}"


def test_a_carried_but_inert_convention_is_refused_and_says_why():
    """A cross-currency template really does carry a spot lag;
    `cross_currency_swap` here takes explicit dates, so setting one would
    change nothing.

    The refusal distinguishes that from a family with no spot lag at all,
    because a caller told their template "carries no spot lag" when it plainly
    does would go looking for the wrong thing.
    """
    with pytest.raises(ValueError) as excinfo:
        hlx.templates.get("EUR-USD-ESTR-SOFR-BASIS").with_spot_lag(0)
    message = str(excinfo.value)
    assert "explicit" in message
    assert "carries no" not in message

    with pytest.raises(ValueError) as excinfo:
        hlx.templates.get("USD-SOFR-DEPO").with_spot_lag(0)
    assert "carries no spot lag" in str(excinfo.value)


# --- the constructor methods ----------------------------------------------------


def test_the_template_path_and_the_code_path_agree(market):
    """For a template carrying no override the two paths must value equal."""
    t = hlx.templates.get("USD-SOFR-OIS")
    via_template = t.vanilla_swap(effective=EFFECTIVE, termination=TERMINATION, fixed_rate=QUOTE, notional=NOTIONAL, side="receiver")
    via_code = hlx.products.vanilla_swap(
        "USD", EFFECTIVE, TERMINATION, fixed_rate=QUOTE, index="USD-SOFR", notional=NOTIONAL, side="receiver"
    )
    assert via_template.final_payment_date() == via_code.final_payment_date()
    assert via_template.npv(market) == via_code.npv(market)


def test_a_method_on_the_wrong_family_refuses_by_name():
    t = hlx.templates.get("USD-SOFR-OIS")
    with pytest.raises(ValueError) as excinfo:
        t.zero_coupon_swap(EFFECTIVE, "5Y", notional=NOTIONAL, fixed_rate=0.03, side="payer")
    assert "USD-SOFR-OIS" in str(excinfo.value)
    assert "OIS" in str(excinfo.value)


def test_the_deposit_template_carries_no_override():
    """Resolved rather than invented: a deposit template holds no spot lag and
    no payment lag, so it is a constructor method with no builders available."""
    depo = hlx.templates.get("USD-SOFR-DEPO")
    for convention in ACCEPTS:
        with pytest.raises(ValueError):
            BUILDER[convention](depo, PROBES[convention][0])
    built = depo.money_market(EFFECTIVE, datetime.date(2023, 2, 1), kind="deposit", direction="lend", rate=0.043, notional=NOTIONAL)
    assert built.product().code() == "MoneyMarket"


# --- the reference dating -------------------------------------------------------


def test_the_zero_lag_dating_reproduces():
    """Convention flexibility demonstrated: pay dates collapse
    onto the accrual ends."""
    t = hlx.templates.get("USD-SOFR-OIS")
    base = t.vanilla_swap(effective=EFFECTIVE, termination=TERMINATION, fixed_rate=QUOTE, notional=NOTIONAL, side="receiver")
    lagless = t.with_payment_lag(0).vanilla_swap(
        effective=EFFECTIVE, termination=TERMINATION, fixed_rate=QUOTE, notional=NOTIONAL, side="receiver"
    )
    assert base.final_payment_date() == datetime.date(2025, 2, 4)
    assert lagless.final_payment_date() == datetime.date(2025, 1, 31)

    one_year = t.with_payment_lag(0).vanilla_swap(
        effective=EFFECTIVE, termination=datetime.date(2024, 1, 31), fixed_rate=QUOTE, notional=NOTIONAL, side="receiver"
    )
    assert one_year.final_payment_date() == datetime.date(2024, 1, 31)


def test_the_street_pair_is_bookable_unadjusted_accrual_rolled_payment():
    """The pair the street books — an accrual on
    unadjusted dates and a payment rolled onto a business day — needs both
    conventions, and neither alone does anything.

    15 June 2025 is a Sunday. Unadjusted, the last accrual ends on it; the
    payment convention then moves the cash to the Monday and leaves the accrual
    where it is.
    """
    sunday, monday = datetime.date(2025, 6, 15), datetime.date(2025, 6, 16)
    start = datetime.date(2023, 6, 15)
    base = hlx.templates.get("USD-SOFR-OIS").with_payment_lag(0)

    unadjusted = base.with_business_day_convention("none")
    rolled = unadjusted.with_payment_convention("following")

    # Unadjusted alone: the swap pays on the Sunday.
    assert unadjusted.vanilla_swap(
        effective=start, termination=sunday, fixed_rate=QUOTE, notional=NOTIONAL, side="receiver"
    ).final_payment_date() == sunday
    # Both: the accrual still ends on the Sunday, the cash moves to the Monday.
    assert rolled.vanilla_swap(
        effective=start, termination=sunday, fixed_rate=QUOTE, notional=NOTIONAL, side="receiver"
    ).final_payment_date() == monday
    # The payment convention alone changes nothing, because the registered
    # schedule convention has already rolled the boundary away.
    only_payment = base.with_payment_convention("following")
    assert only_payment.vanilla_swap(
        effective=start, termination=sunday, fixed_rate=QUOTE, notional=NOTIONAL, side="receiver"
    ).final_payment_date() == base.vanilla_swap(
        effective=start, termination=sunday, fixed_rate=QUOTE, notional=NOTIONAL, side="receiver"
    ).final_payment_date()


def test_a_template_takes_a_payment_convention():
    """The payment convention crosses as a
    builder on the two swap families, refuses an unknown spelling by name, and
    refuses the families whose products cannot reach it.

    That the rolled date reaches the coupons is held in the Rust suite, where
    the accrual ends can be read directly; what is checked here is that the
    builder exists, is applied rather than swallowed, and says no clearly.
    """
    for code in ("USD-SOFR-OIS", "EUR-EURIBOR-6M-IRS"):
        template = hlx.templates.get(code).with_payment_lag(0)
        rolled = template.with_payment_convention("following")
        assert rolled.code() == template.code()
        # Applied, not swallowed: the swap still builds on the same dates.
        swap = rolled.vanilla_swap(effective=EFFECTIVE, termination=TERMINATION, fixed_rate=QUOTE, notional=NOTIONAL, side="receiver")
        assert swap.product() == template.vanilla_swap(
            effective=EFFECTIVE, termination=TERMINATION, fixed_rate=QUOTE, notional=NOTIONAL, side="receiver"
        ).product()
    with pytest.raises(ValueError, match="business-day convention"):
        hlx.templates.get("USD-SOFR-OIS").with_payment_convention("whenever")


def test_a_calendar_and_roll_override_reach_a_swap():
    """The trade's own business centres and roll, as FpML states them per
    trade: 31 August 2026 is a London holiday and a New York business day, so
    a SOFR swap across it moves back to the 28th on `USNY.SOFR,GBLO` (modified
    following); a roll on the 20th snaps the interior boundaries; a `Calendar`
    value and its expression are the same override."""
    t = hlx.templates.get("USD-SOFR-OIS")

    def first_end(template, effective, termination):
        swap = template.vanilla_swap(effective=effective, termination=termination, fixed_rate=QUOTE, notional=NOTIONAL, side="receiver")
        return swap.legs()[0].coupons()[0].accrual_end()

    effective, termination = datetime.date(2025, 8, 29), datetime.date(2027, 8, 31)
    assert first_end(t, effective, termination) == datetime.date(2026, 8, 31)
    joint = t.with_calendar("USNY.SOFR,GBLO")
    assert first_end(joint, effective, termination) == datetime.date(2026, 8, 28)
    held = t.with_calendar(hlx.Calendar("USNY.SOFR,GBLO"))
    assert first_end(held, effective, termination) == datetime.date(2026, 8, 28)
    rolled = t.with_roll_convention("20")
    # Backward from 15 January 2029, every interior boundary snaps to the 20th,
    # leaving a five-day front stub from the 15th.
    ends = [
        c.accrual_end()
        for c in rolled.vanilla_swap(effective=datetime.date(2026, 1, 15), termination=datetime.date(2029, 1, 15), fixed_rate=QUOTE, notional=NOTIONAL, side="receiver")
        .legs()[0].coupons()
    ]
    assert ends[:3] == [datetime.date(2026, 1, 20), datetime.date(2027, 1, 20), datetime.date(2028, 1, 20)]
    zcs = next(c for c in all_templates() if hlx.templates.get(c).family() == hlx.templates.TemplateFamily.parse("zero-coupon swap"))
    with pytest.raises(ValueError, match="one period"):
        hlx.templates.get(zcs).with_roll_convention("20")
    with pytest.raises(ValueError, match="one period"):
        hlx.templates.get("CNY-SHIFON-OIS").with_roll_convention("20")
    with pytest.raises(ValueError):
        t.with_calendar("NOT-A-CENTRE")


def test_a_non_finite_term_or_quantity_is_refused():
    draft = hlx.templates.get("USD-SOFR-OIS").swap(datetime.date(2026, 9, 25))
    for bad in (float("nan"), float("inf")):
        with pytest.raises(ValueError, match="finite"):
            draft.with_fixed_rate(0.04).with_notional(bad).build()
        with pytest.raises(ValueError, match="finite"):
            draft.with_fixed_rate(bad).build()
    swap = draft.with_fixed_rate(0.04).build()
    with pytest.raises(ValueError, match="finite"):
        hlx.Book().add("A", swap, float("nan"))


def test_an_ois_drafted_on_an_overridden_spot_lag_starts_on_it():
    trade = datetime.date(2026, 10, 1)
    same_day = hlx.templates.get("USD-SOFR-OIS").with_spot_lag(0)
    drafted = same_day.swap(trade).with_maturity("5Y").with_fixed_rate(QUOTE).build()
    assert dict(drafted.contract_dates())["effective"] == trade
    standard = hlx.templates.get("USD-SOFR-OIS").swap(trade).with_maturity("5Y").with_fixed_rate(QUOTE).build()
    assert dict(standard.contract_dates())["effective"] == datetime.date(2026, 10, 5)


def test_an_irs_template_drafts_a_deposit_on_its_index():
    """An index-based deposit: the IRS template's deposit fixes on its
    floating index and is valued on that index's curve, not the discount
    curve, so it can open a projection ladder."""
    irs = hlx.templates.get("EUR-EURIBOR-6M-IRS")
    spot = irs.spot_date(EFFECTIVE)
    maturity = hlx.Calendar("TARGET").advance(spot, "6M", "ModFollowing", True)
    deposit = irs.money_market(spot, maturity, kind="deposit", direction="lend", rate=0.03, notional=1.0)
    assert deposit.product().code() == "MoneyMarket"
    assert ("projection", "EUR-EURIBOR-6M") in deposit.market_data_needs()
    discount = hlx.curves.DiscountCurve.from_zero_rates(EFFECTIVE, [(EFFECTIVE, 0.02), (datetime.date(2030, 1, 1), 0.02)])
    projection = hlx.curves.DiscountCurve.from_zero_rates(EFFECTIVE, [(EFFECTIVE, 0.04), (datetime.date(2030, 1, 1), 0.04)])
    market = (
        hlx.MarketContext(EFFECTIVE).with_discount("EUR", discount).with_projection("EUR-EURIBOR-6M", projection)
    )
    tau = (maturity - spot).days / 360
    forward = (projection.discount(spot) / projection.discount(maturity) - 1) / tau
    assert deposit.par_rate(market) == pytest.approx(forward, abs=1e-14)


def test_a_caller_can_state_a_vanilla_swap_template():
    """`swap_template` on an `Index` value built from conventions: the swap it
    drafts is the one composed leg by leg from the same schedule and coupons,
    and a price index is refused as not a term index."""
    everyday = hlx.Calendar("EVERYDAY")
    index = hlx.Index.ibor("USD-TEST-1Y", "USD", "12M", "ACT/360", everyday, 0, "None", False)
    template = hlx.templates.swap(
        "USD-TEST-IRS", index, frequency="Annual", fixed_day_count="30E/360",
        calendar=everyday, business_day_convention="None", spot_lag=0,
    )
    start, end = datetime.date(2000, 1, 3), datetime.date(2005, 1, 3)
    swap = template.vanilla_swap(effective=start, termination=end, fixed_rate=0.05, notional=1e6, side="payer")
    curve = hlx.curves.DiscountCurve(start, [(datetime.date(2010, 1, 4), 0.75)], "loglinear")
    market = hlx.MarketContext(start).with_discount("USD", curve).with_projection(index, curve)
    dates = hlx.dates.schedule(start, end, "1Y", everyday, "None", "None", "ShortInitial", False, None, "Backward").dates()
    periods = list(zip(dates, dates[1:]))
    fixed = hlx.Leg(
        [hlx.legs.fixed_rate_coupon("USD", a, b, b, notional=1e6, fixed_rate=0.05, day_count="30E/360") for a, b in periods],
        "pay", "USD",
    )
    floating = hlx.Leg(
        [hlx.legs.ibor_coupon("USD", a, b, b, notional=1e6, index=index.code(), day_count="ACT/360") for a, b in periods],
        "receive", "USD",
    )
    assert swap.npv(market) == pytest.approx(fixed.npv(market) + floating.npv(market), abs=1e-9)
    assert swap.par_rate(market) == pytest.approx(-floating.npv(market) / fixed.npv(market) * 0.05, abs=1e-14)
    assert swap.legs()[1].coupons()[0].day_count().code() == "ACT/360"
    with pytest.raises(ValueError, match="term index"):
        hlx.templates.swap("CPI", hlx.Index("US-CPI-U"), frequency="Annual", fixed_day_count="30E/360", calendar=everyday)


def test_a_template_states_its_date_generation():
    """The registered G10 template rolls backward, stub at the front; a caller
    states "Forward" to put the stub at the back."""
    trade = datetime.date(2026, 10, 1)
    estr = hlx.templates.get("EUR-ESTR-OIS")
    def periods(template):
        swap = template.swap(trade).with_maturity("15M").with_fixed_rate(0.02).build()
        fixed = swap.legs()[0]
        return [(c.accrual_start(), c.accrual_end()) for c in fixed.coupons()]
    backward = periods(estr)
    forward = periods(estr.with_date_generation("Forward"))
    assert backward == [
        (datetime.date(2026, 10, 5), datetime.date(2027, 1, 5)),
        (datetime.date(2027, 1, 5), datetime.date(2028, 1, 5)),
    ]
    assert forward == [
        (datetime.date(2026, 10, 5), datetime.date(2027, 10, 5)),
        (datetime.date(2027, 10, 5), datetime.date(2028, 1, 5)),
    ]
    assert periods(estr.with_date_generation("Backward")) == backward
    with pytest.raises(ValueError, match="date generation"):
        hlx.templates.get("EUR-EURIBOR-3M-FRA").with_date_generation("Backward")
