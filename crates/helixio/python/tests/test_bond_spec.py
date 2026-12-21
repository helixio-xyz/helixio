"""A bond stated as data: `bonds.BondSpec` converts to the `FixedRateBond` it
describes and back, refuses by identifier, and travels like any engine value.
"""

import copy
import datetime as dt
import pickle

import pytest

import helixio as hlx

UST = "US0000000004"
ISSUE, MATURITY = dt.date(2023, 11, 15), dt.date(2033, 11, 15)
SETTLES = dt.date(2026, 9, 25)


def spec(identifier=UST, **terms):
    terms = {"coupon": 0.045, "frequency": "6M", "day_count": "ACT/ACT.ICMA", **terms}
    return hlx.bonds.BondSpec(identifier, "USD", ISSUE, MATURITY, **terms)


def by_hand(**terms):
    terms = {"coupon": 0.045, "frequency": "6M", "day_count": "ACT/ACT.ICMA", **terms}
    return hlx.products.fixed_rate_bond("USD", ISSUE, MATURITY, **terms)


# --- construction ------------------------------------------------------------


def test_a_spec_reads_back_the_terms_it_was_built_from():
    s = spec(aliases=["TEST-ALIAS", "UST 4.5 2033"], face=1_000.0)
    assert s.identifier == UST
    assert s.aliases == ["TEST-ALIAS", "UST 4.5 2033"]
    assert s.currency == "USD"
    assert s.coupon == 0.045
    assert s.frequency == hlx.dates.Frequency.SemiAnnual
    assert s.day_count == hlx.dates.DayCountFraction.ActActIcma
    assert s.face == 1_000.0
    assert (s.issue, s.maturity) == (ISSUE, MATURITY)
    assert spec().aliases == [] and spec().face == 100.0


def test_dates_and_vocabulary_take_either_spelling():
    typed = hlx.bonds.BondSpec(
        UST, "USD", ISSUE, MATURITY, coupon=0.045,
        frequency=hlx.dates.Frequency.SemiAnnual,
        day_count=hlx.dates.DayCountFraction.ActActIcma,
    )
    spelled = hlx.bonds.BondSpec(
        UST, "USD", "2023-11-15", "2033-11-15", coupon=0.045,
        frequency="6M", day_count="ACT/ACT.ICMA",
    )
    assert typed == spelled


def test_the_terms_are_keyword_only():
    with pytest.raises(TypeError):
        hlx.bonds.BondSpec(UST, "USD", ISSUE, MATURITY, 0.045, "6M", "ACT/ACT.ICMA")


def test_a_misspelt_term_is_refused_where_it_is_stated():
    with pytest.raises(ValueError):
        spec(frequency="sometimes")
    with pytest.raises(ValueError):
        hlx.bonds.BondSpec(UST, "DOLLARS", ISSUE, MATURITY, coupon=0.045, frequency="6M", day_count="ACT/360")
    with pytest.raises(ValueError):
        spec(seniority="Uppermost")
    with pytest.raises(ValueError):
        spec(yield_convention="Whenever")


def test_every_optional_term_is_accepted_and_kept():
    s = spec(
        aliases=["TEST-ALIAS"],
        settlement_days=1,
        end_of_month=True,
        ex_div={"days": 7, "day_type": "Business"},
        calc_method=26,
        schedule=[ISSUE, dt.date(2024, 5, 15), MATURITY],
        yield_convention="UsStreet",
        seniority="SeniorUnSec",
        repo_group="GC:USD",
        credit_entity="ACME/SeniorUnSec/XR14/USD",
        coupon_step_days=182,
        ex_div_dates=[(dt.date(2024, 5, 15), "2024-05-03")],
        pays_in_kind=True,
    )
    assert s != spec(aliases=["TEST-ALIAS"])
    assert pickle.loads(pickle.dumps(s)) == s


# --- the bond ----------------------------------------------------------------


def test_a_spec_becomes_the_bond_built_field_by_field():
    """Accrued and yield for a price and settlement are those of the same
    bond built with `fixed_rate_bond`."""
    from_spec, built = spec().to_bond(), by_hand()
    assert isinstance(from_spec, hlx.products.FixedRateBond)
    assert from_spec.accrued(SETTLES) == built.accrued(SETTLES)
    assert from_spec.yield_(98.5, SETTLES) == built.yield_(98.5, SETTLES)
    assert from_spec.price(0.047, SETTLES) == built.price(0.047, SETTLES)
    assert repr(from_spec) == repr(built)


def test_aliases_do_not_change_the_bond():
    assert repr(spec(aliases=["X", "Y"]).to_bond()) == repr(spec().to_bond())
    assert spec(aliases=["X"]).to_bond().accrued(SETTLES) == spec().to_bond().accrued(SETTLES)


def test_a_bond_round_trips_through_its_spec():
    for bond in (
        by_hand(),
        by_hand(face=1_000.0),
        by_hand().with_ex_div(7, "Business"),
        hlx.products.fixed_rate_bond(
            "USD", "2024-11-30", "2029-11-30", coupon=0.04, frequency="6M", day_count="ACT/ACT.ICMA"
        ).with_end_of_month(),
    ):
        stated = hlx.bonds.BondSpec.of("X", bond)
        assert stated.identifier == "X"
        back = stated.to_bond()
        assert repr(back) == repr(bond)
        for settles in (SETTLES, dt.date(2027, 3, 1)):
            assert back.accrued(settles) == bond.accrued(settles)
            assert back.yield_(101.25, settles) == bond.yield_(101.25, settles)
        # And the spec of the bond that came back is the spec it came from.
        assert hlx.bonds.BondSpec.of("X", back) == stated


def test_of_carries_the_aliases_it_is_given():
    stated = hlx.bonds.BondSpec.of(UST, by_hand(), aliases=["UST 4.5 2033"])
    assert stated == spec(aliases=["UST 4.5 2033"])
    assert stated != spec()


def test_a_bond_a_spec_cannot_state_is_refused_by_identifier():
    amortising = hlx.products.fixed_rate_bond(
        "USD", "2024-01-15", "2026-01-15", coupon=0.05, frequency="6M", day_count="30/360"
    ).with_payment_calendar(hlx.Calendar("USNY"))
    with pytest.raises(ValueError, match="security AMORT-1.*cannot state"):
        hlx.bonds.BondSpec.of("AMORT-1", amortising)


def test_an_amortising_bond_is_stated_as_a_sinking_fund():
    amortising = hlx.products.fixed_rate_bond(
        "USD", "2024-01-15", "2026-01-15", coupon=0.05, frequency="6M", day_count="30/360"
    ).with_amortisation([1.0, 0.75, 0.5, 0.25])
    stated = hlx.bonds.BondSpec.of("AMORT-1", amortising)
    assert stated.sinking == [
        (dt.date(2024, 7, 15), 25.0), (dt.date(2025, 1, 15), 25.0), (dt.date(2025, 7, 15), 25.0),
    ]
    assert hlx.bonds.BondSpec.of("AMORT-1", stated.to_bond()) == stated


# --- refusal by identifier ---------------------------------------------------


def test_a_maturity_before_issue_is_refused_by_identifier():
    inverted = hlx.bonds.BondSpec(
        UST, "USD", MATURITY, ISSUE, coupon=0.045, frequency="6M", day_count="ACT/ACT.ICMA"
    )
    with pytest.raises(ValueError, match=UST) as refused:
        inverted.to_bond()
    assert "maturity" in str(refused.value)


def test_an_unregistered_calc_type_is_refused_by_identifier():
    with pytest.raises(ValueError, match=UST):
        spec(calc_method=9_999).to_bond()
    assert spec(calc_method=26).to_bond().is_ex_div(dt.date(2026, 11, 10))


# --- a value like any other --------------------------------------------------


def test_equality_is_by_value():
    assert spec() == spec()
    assert spec() != spec(coupon=0.05)
    assert spec() != spec("US0000000000")
    assert spec() != "a string"


def test_the_repr_states_the_identifier_and_terms():
    text = repr(spec(aliases=["TEST-ALIAS"], face=1_000.0))
    assert text.startswith(f'BondSpec("{UST}", "USD", datetime.date(2023, 11, 15), datetime.date(2033, 11, 15)')
    assert "coupon=0.045" in text
    assert "frequency=Frequency.SemiAnnual" in text
    assert "day_count=DayCountFraction.ActActIcma" in text
    assert "face=1000.0" in text and 'aliases=["TEST-ALIAS"]' in text
    assert "face" not in repr(spec()) and "aliases" not in repr(spec())


def test_a_spec_pickles_and_copies():
    s = spec(aliases=["TEST-ALIAS"], ex_div={"days": 7, "day_type": "Business"})
    assert pickle.loads(pickle.dumps(s)) == s
    assert copy.copy(s) == s and copy.deepcopy(s) == s
    assert pickle.loads(pickle.dumps(s)).to_bond().accrued(SETTLES) == s.to_bond().accrued(SETTLES)


def test_a_spec_is_frozen():
    with pytest.raises(AttributeError):
        spec().coupon = 0.05


# --- irregular first and final periods ---------------------------------------

OFF_CYCLE = dt.date(2026, 1, 15)  # issued between the 15 May / 15 November coupons
LONG_FIRST = dt.date(2026, 11, 15)
ENDS = dt.date(2031, 5, 15)


def off_cycle(**terms):
    terms = {"coupon": 0.04, "frequency": "6M", "day_count": "ACT/ACT.ICMA", **terms}
    return hlx.bonds.BondSpec("GB00LONGFRST", "GBP", OFF_CYCLE, ENDS, **terms)


def off_cycle_by_hand():
    return hlx.products.fixed_rate_bond(
        "GBP", OFF_CYCLE, ENDS, coupon=0.04, frequency="6M", day_count="ACT/ACT.ICMA"
    )


def first_flow(bond):
    row = bond.flows(OFF_CYCLE).to_records()[0]
    return row["accrual_end"], row["amount"]


def test_a_long_first_coupon_is_stated():
    stated = off_cycle(first_coupon=LONG_FIRST)
    assert stated.first_coupon == LONG_FIRST and stated.penultimate_coupon is None
    built = off_cycle_by_hand().with_first_coupon(LONG_FIRST)
    date, amount = first_flow(stated.to_bond())
    assert date == LONG_FIRST
    assert amount == first_flow(built)[1]
    # A full period and the 120 of 181 days before it, not one period's 2.0.
    assert amount == pytest.approx(2.0 * (1.0 + 120.0 / 181.0), abs=1e-12)
    # A date is read as text too.
    assert off_cycle(first_coupon="2026-11-15") == stated


def test_a_bond_with_a_long_first_coupon_round_trips():
    bond = off_cycle_by_hand().with_first_coupon(LONG_FIRST)
    stated = hlx.bonds.BondSpec.of("GB00LONGFRST", bond)
    assert stated == off_cycle(first_coupon=LONG_FIRST)
    back = stated.to_bond()
    assert repr(back) == repr(bond)
    assert back.flows(OFF_CYCLE).to_rows() == bond.flows(OFF_CYCLE).to_rows()
    for settles in (dt.date(2026, 6, 1), dt.date(2027, 3, 1)):
        assert back.accrued(settles) == bond.accrued(settles)
        assert back.yield_(101.25, settles) == bond.yield_(101.25, settles)


def test_an_irregular_final_period_round_trips():
    penultimate = dt.date(2031, 3, 15)
    bond = off_cycle_by_hand().with_penultimate_coupon(penultimate)
    stated = hlx.bonds.BondSpec.of("GB00LONGFRST", bond)
    assert stated.penultimate_coupon == penultimate
    assert stated == off_cycle(penultimate_coupon=penultimate)
    back = stated.to_bond()
    assert back.flows(OFF_CYCLE).to_rows() == bond.flows(OFF_CYCLE).to_rows()


@pytest.mark.parametrize("date", [OFF_CYCLE, dt.date(2025, 11, 15), ENDS])
def test_a_first_coupon_outside_the_bonds_life_is_refused_by_identifier(date):
    with pytest.raises(ValueError, match="security GB00LONGFRST"):
        off_cycle(first_coupon=date).to_bond()


def test_a_coupon_date_beside_a_schedule_is_refused_by_identifier():
    schedule = [OFF_CYCLE, LONG_FIRST, ENDS]
    for dates in ({"first_coupon": LONG_FIRST}, {"penultimate_coupon": dt.date(2030, 11, 15)}):
        with pytest.raises(ValueError, match="security GB00LONGFRST.*not both"):
            off_cycle(schedule=schedule, **dates).to_bond()


def test_a_spec_stating_no_coupon_dates_is_unchanged():
    plain = off_cycle()
    assert plain.first_coupon is None and plain.penultimate_coupon is None
    assert "first_coupon" not in repr(plain) and "penultimate_coupon" not in repr(plain)
    # The off-cycle issue alone still makes the short first period it always made.
    date, amount = first_flow(plain.to_bond())
    assert date == dt.date(2026, 5, 15)
    assert amount == pytest.approx(2.0 * 120.0 / 181.0, abs=1e-12)
    assert hlx.bonds.BondSpec.of("GB00LONGFRST", plain.to_bond()) == plain


def test_coupon_dates_show_in_the_repr_and_survive_a_pickle():
    stated = off_cycle(first_coupon=LONG_FIRST, penultimate_coupon=dt.date(2030, 5, 15))
    assert "first_coupon=datetime.date(2026, 11, 15)" in repr(stated)
    assert "penultimate_coupon=datetime.date(2030, 5, 15)" in repr(stated)
    assert pickle.loads(pickle.dumps(stated)) == stated
    assert stated != off_cycle(first_coupon=LONG_FIRST)


# --- calculation types and day-stepped coupons --------------------------------


def test_a_bills_calc_type_sets_its_default_yield():
    """A synthetic bill with 40 days to run quotes on simple interest."""
    def bill(**terms):
        return hlx.bonds.BondSpec(
            "TEST-EGP", "EGP", "2026-01-01", "2027-01-01",
            coupon=0.0, frequency="12M", day_count="ACT/365.FIXED", **terms,
        ).to_bond()

    settles = dt.date(2026, 11, 22)
    simple = (100.0 / 96.0 - 1.0) * 365.0 / 40.0
    assert bill(calc_method=990).yield_(96.0, settles) == pytest.approx(simple, abs=1e-10)
    # Without the calc type, or with a convention named, it compounds.
    assert bill().yield_(96.0, settles) != pytest.approx(simple, abs=1e-4)
    assert bill(calc_method=990).yield_(96.0, settles, yield_convention="annual") == pytest.approx(
        bill().yield_(96.0, settles), abs=1e-14
    )


def test_a_turkish_bond_steps_its_coupons_in_days():
    """Four periods of 182 days drift from a calendar-month schedule."""
    issue = dt.date(2026, 1, 5)
    ends = [issue + dt.timedelta(days=182 * n) for n in range(1, 5)]
    bond = hlx.bonds.BondSpec(
        "TEST-TRY", "TRY", issue, ends[-1],
        coupon=0.20, frequency="6M", day_count="ACT/ACT.ICMA",
        calc_method=1014, coupon_step_days=182, first_coupon=ends[0],
    ).to_bond()
    assert list(bond.flows(issue)["accrual_end"]) == ends


def test_an_accrual_roll_is_stated_and_rolls_the_coupon_dates():
    """Sunday 22 November 2026 rolls to Monday the 23rd on
    Hong Kong's calendar, stated explicitly or implied by calc type 1385."""
    def cgb(**terms):
        return hlx.bonds.BondSpec(
            "TEST-CNY", "CNY", "2025-05-22", "2030-05-22",
            coupon=0.04, frequency="6M", day_count="ACT/365.FIXED", **terms,
        )

    stated = cgb(accrual_roll={"convention": "MODFOLLOWING", "calendar": "HKHK"})
    assert stated.accrual_roll == {"convention": "MODFOLLOWING", "calendar": "HKHK"}
    assert "accrual_roll=" in repr(stated)
    for spec in (stated, cgb(calc_method=1385)):
        assert spec.to_bond().accrued(dt.date(2026, 11, 25)) == pytest.approx(4.0 * 2 / 365, abs=1e-12)
    assert hlx.bonds.BondSpec.of("X", stated.to_bond()).accrual_roll == {"convention": "MODFOLLOWING", "calendar": "HKHK"}
    with pytest.raises(ValueError):
        cgb(accrual_roll={"convention": "MODFOLLOWING", "calendar": "XXXX"})


def test_a_linker_is_stated_and_becomes_its_inflation_linked_bond():
    """A synthetic linker's real twin discounts semiannual coupon payments."""
    tips = hlx.bonds.BondSpec(
        "TEST-TIPS", "USD", "2024-01-01", "2040-01-01",
        coupon=0.02, frequency="6M", day_count="ACT/ACT.ICMA", calc_method=621,
        linker={"index": "US-CPI-U", "base_index": 200.0, "lag_months": 3, "index_interpolation": "Interpolated", "redemption_floor": True},
    )
    assert tips.linker == {
        "index": "US-CPI-U", "base_index": 200.0, "lag_months": 3,
        "index_interpolation": "interpolated", "redemption_floor": True,
    }
    assert "linker=" in repr(tips)
    # Settle on a coupon date. Fourteen years remain, with 28 coupons of 1.
    rate = 0.03
    discount = 1 / (1 + rate / 2)
    clean = sum(discount**n for n in range(1, 29)) + 100 * discount**28
    assert tips.to_bond().yield_(clean, dt.date(2026, 1, 1)) == pytest.approx(rate, abs=1e-10)
    assert tips.to_linker() is not None
    with pytest.raises(ValueError):
        hlx.bonds.BondSpec(
            "X", "USD", "2016-02-15", "2046-02-15", coupon=0.01, frequency="6M",
            day_count="ACT/ACT.ICMA", linker={"index": "NOT-AN-INDEX", "base_index": 100.0, "lag_months": 3, "index_interpolation": "Interpolated", "redemption_floor": True},
        )
