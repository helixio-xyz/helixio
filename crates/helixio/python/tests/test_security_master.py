"""A market holds bond reference data by identifier, at every date, and fills
it from any object with a `securities(ask)` method.
"""

import datetime as dt
import pickle

import pytest

import helixio as hlx

AS_OF = dt.date(2026, 9, 25)
UST, BUND = "US0000000004", "DE0000000003"
ALIAS, TICKER = "TEST-ALIAS", "UST 4.5 2033"


def ust(**terms):
    return hlx.bonds.BondSpec(
        UST, "USD", "2023-11-15", "2033-11-15",
        coupon=0.045, frequency="6M", day_count="ACT/ACT.ICMA", **terms,
    )


def bund(**terms):
    return hlx.bonds.BondSpec(
        BUND, "EUR", "2023-08-15", "2033-08-15",
        coupon=0.026, frequency="12M", day_count="ACT/ACT.ICMA", **terms,
    )


class Desk:
    """A security source: a plain class with `securities(ask)`, no base."""

    def __init__(self, answers):
        self.answers = dict(answers)
        self.asks = []

    def securities(self, ask):
        self.asks.append(ask)
        return {i: self.answers[i] for i in ask.ids if i in self.answers}


def securities_of(market):
    return [key for kind, key in market.contents() if kind == "security"]


# --- A market holds securities by identifier ---------------------------------


def test_a_bound_security_is_read_back():
    market = hlx.MarketContext(AS_OF).with_securities([ust()])
    assert market.security(UST) == ust()
    assert market.try_security(UST) == ust()


def test_securities_are_listed_in_the_contents():
    market = hlx.MarketContext(AS_OF).with_securities([ust(), bund()])
    assert securities_of(market) == [BUND, UST]
    assert market.has("security", UST) and market.has("security", BUND)
    assert not market.has("security", "XS0000000000")


def test_an_unknown_identifier_is_refused_as_a_missing_input():
    market = hlx.MarketContext(AS_OF)
    with pytest.raises(hlx.MissingMarketInputError, match=UST) as refused:
        market.security(UST)
    assert isinstance(refused.value, hlx.PricingError)
    assert market.try_security(UST) is None


def test_a_security_survives_a_change_of_date():
    market = hlx.MarketContext(AS_OF).with_securities([ust()])
    assert market.on(dt.date(2026, 9, 28)).security(UST) == ust()
    # An undated market takes it, and the date it moves to sees it.
    undated = hlx.MarketContext().with_securities([ust()])
    assert undated.security(UST) == ust()
    assert undated.on(AS_OF).has("security", UST)


def test_a_later_bind_replaces_the_earlier():
    market = (
        hlx.MarketContext(AS_OF)
        .with_securities([ust(aliases=["OLD"])])
        .with_securities([ust(aliases=["NEW"], face=1_000.0)])
    )
    assert market.security(UST).face == 1_000.0
    assert market.try_security("OLD") is None and market.has("security", "NEW")
    assert securities_of(market) == [UST]


def test_binding_leaves_the_receiver_as_it_was():
    bare = hlx.MarketContext(AS_OF)
    holding = bare.with_securities([ust()])
    assert bare.try_security(UST) is None
    assert bare == holding, "reference data is not part of a market's compared state"


# --- A security is found by any of its identifiers ---------------------------


def test_a_security_is_read_by_an_alias():
    spec = ust(aliases=[ALIAS, TICKER])
    market = hlx.MarketContext(AS_OF).with_securities([spec])
    for identifier in (UST, ALIAS, TICKER):
        assert market.security(identifier) == spec
        assert market.has("security", identifier)


def test_a_security_is_listed_once():
    market = hlx.MarketContext(AS_OF).with_securities([ust(aliases=[ALIAS, TICKER])])
    assert securities_of(market) == [UST]


def test_an_identifier_owned_by_another_security_is_refused():
    market = hlx.MarketContext(AS_OF).with_securities([ust(aliases=["SHARED"])])
    with pytest.raises(ValueError) as refused:
        market.with_securities([bund(aliases=["SHARED"])])
    assert UST in str(refused.value) and BUND in str(refused.value)
    assert securities_of(market) == [UST], "the market is unchanged"
    with pytest.raises(ValueError):
        market.with_securities([bund(aliases=[UST])])


# --- A source serves securities ----------------------------------------------


def test_a_plain_class_is_a_security_source():
    desk = Desk({UST: ust(), BUND: bund()})
    market = hlx.MarketContext(AS_OF).with_securities_from([UST, BUND], desk)
    assert market.security(UST) == ust() and market.security(BUND) == bund()
    assert isinstance(desk.asks[0], hlx.SecurityAsk)
    assert desk.asks[0].ids == [UST, BUND]
    # A dated market also wants each bond's quote at its own date.
    assert repr(desk.asks[0]) == (
        f'SecurityAsk(ids=["{UST}", "{BUND}"], quotes_as_of={AS_OF}, names_as_of={AS_OF})'
    )
    statics_only = Desk({UST: ust()})
    hlx.MarketContext(AS_OF).with_securities_from([UST], statics_only, quotes=False)
    assert repr(statics_only.asks[0]) == f'SecurityAsk(ids=["{UST}"], names_as_of={AS_OF})'
    hlx.MarketContext().with_securities_from([UST], statics_only, quotes=False)
    assert repr(statics_only.asks[1]) == f'SecurityAsk(ids=["{UST}"])'


def test_only_missing_identifiers_are_asked():
    desk = Desk({UST: ust(), BUND: bund()})
    market = hlx.MarketContext(AS_OF).with_securities([ust()])
    filled = market.with_securities_from([UST, BUND], desk)
    assert [ask.ids for ask in desk.asks] == [[BUND]]
    assert securities_of(filled) == [BUND, UST]


def test_an_answer_under_another_identifier_is_matched():
    """Asked by ticker, answered with an ISIN-keyed specification: the market
    holds it under the ISIN and returns it for the ticker."""
    desk = Desk({TICKER: ust()})
    market = hlx.MarketContext(AS_OF).with_securities_from([TICKER], desk)
    assert securities_of(market) == [UST]
    assert market.security(TICKER).identifier == UST
    assert market.security(UST).aliases == [TICKER], "the asked identifier is kept as an alias"


def test_a_security_asked_by_an_alias_is_not_asked_again():
    desk = Desk({TICKER: ust()})
    market = hlx.MarketContext(AS_OF).with_securities([ust(aliases=[ALIAS])])
    assert market.with_securities_from([ALIAS, UST], desk) == market
    assert desk.asks == [], "every identifier was already held"
    # And one learnt from a fill is not asked a second time.
    learnt = hlx.MarketContext(AS_OF).with_securities_from([TICKER], desk)
    learnt.with_securities_from([TICKER], desk)
    assert len(desk.asks) == 1


def test_the_ask_dates_the_quotes_and_never_the_static():
    past = dt.date(2020, 1, 2)
    desk = Desk({UST: ust()})
    hlx.MarketContext(past).with_securities_from([UST], desk)
    (ask,) = desk.asks
    assert ask.ids == [UST]
    assert not hasattr(ask, "as_of"), "the reference data has no date"
    assert [name for name in dir(ask) if not name.startswith("_")] == [
        "ids", "names_as_of", "quotes_as_of",
    ]
    assert ask.quotes_as_of == past, "quotes are wanted at the market's date"
    assert ask.names_as_of == past, "a name that moves is read on the market's date"
    # Declined, the ask is for reference data alone, and still says the day
    # a name is read on: a benchmark is the bond its curve held then.
    declined = Desk({UST: ust()})
    hlx.MarketContext(past).with_securities_from([UST], declined, quotes=False)
    assert declined.asks[0].quotes_as_of is None
    assert declined.asks[0].names_as_of == past
    # An undated market fills too: there is no date to state.
    undated = Desk({UST: ust()})
    assert hlx.MarketContext().with_securities_from([UST], undated).has("security", UST)
    assert undated.asks[0].quotes_as_of is None and undated.asks[0].names_as_of is None


def test_the_source_defaults_to_the_markets_own():
    class Both(Desk):
        def fetch(self, demand, as_of):  # pragma: no cover - never fetched here
            raise LookupError("no market data")

    desk = Both({UST: ust()})
    # Reference data alone: with quotes, the market's own `fetch` is asked too.
    market = hlx.MarketContext(AS_OF).with_data_source(desk).with_securities_from([UST], quotes=False)
    assert market.security(UST) == ust() and len(desk.asks) == 1

    with pytest.raises(ValueError, match="needs a source"):
        hlx.MarketContext(AS_OF).with_data_source(None).with_securities_from([UST])

    class FetchOnly:
        def fetch(self, demand, as_of):  # pragma: no cover - never fetched here
            raise LookupError("no market data")

    with pytest.raises(ValueError, match="securities"):
        hlx.MarketContext(AS_OF).with_data_source(FetchOnly()).with_securities_from([UST])
    with pytest.raises(TypeError, match="securities"):
        hlx.MarketContext(AS_OF).with_securities_from([UST], FetchOnly())


# --- An unanswered security is a named gap -----------------------------------


def test_the_source_omits_an_identifier():
    desk = Desk({UST: ust()})
    with pytest.raises(hlx.SnapshotError, match=BUND) as refused:
        hlx.MarketContext(AS_OF).with_securities_from([UST, BUND, "XS0000000000"], desk)
    gaps = refused.value.gaps
    assert list(gaps["family"]) == ["security", "security"]
    assert list(gaps["key"]) == [BUND, "XS0000000000"], "every unanswered identifier, in one refusal"
    assert UST not in str(refused.value)


def test_the_source_raises():
    class Down:
        def securities(self, ask):
            raise ConnectionError("the terminal is down")

    with pytest.raises(hlx.SourceError, match="Down") as refused:
        hlx.MarketContext(AS_OF).with_securities_from([UST], Down())
    assert not isinstance(refused.value, hlx.SnapshotError), "a failure is not a gap"
    assert isinstance(refused.value.__cause__, ConnectionError)
    assert "the terminal is down" in str(refused.value)


def test_the_source_answers_an_invalid_specification():
    inverted = hlx.bonds.BondSpec(
        BUND, "EUR", "2033-08-15", "2023-08-15", coupon=0.026, frequency="12M", day_count="ACT/ACT.ICMA"
    )
    desk = Desk({UST: ust(), BUND: inverted})
    with pytest.raises(ValueError, match=BUND) as refused:
        hlx.MarketContext(AS_OF).with_securities_from([UST, BUND], desk)
    assert not isinstance(refused.value, hlx.HelixError) or BUND in str(refused.value)


def test_a_source_answering_the_wrong_shape_is_malformed():
    class ListDesk:
        def securities(self, ask):
            return [ust()]

    with pytest.raises(hlx.SourceError, match="mapping"):
        hlx.MarketContext(AS_OF).with_securities_from([UST], ListDesk())

    class AsyncDesk:
        async def securities(self, ask):  # pragma: no cover - closed, never run
            return {UST: ust()}

    with pytest.raises(hlx.SourceError, match="awaitable"):
        hlx.MarketContext(AS_OF).with_securities_from([UST], AsyncDesk())


# --- Saved state -------------------------------------------------------------


def test_a_pickled_market_keeps_its_securities():
    market = hlx.MarketContext(AS_OF).with_securities([ust(aliases=[ALIAS]), bund()])
    back = pickle.loads(pickle.dumps(market))
    assert securities_of(back) == [BUND, UST]
    assert back.security(ALIAS) == ust(aliases=[ALIAS])
    assert back.security(BUND) == bund()


# --- Filling securities also fetches their quotes -----------------------------


def flat_usd(on=AS_OF, rate=0.04):
    import math

    pillars = [
        (dt.date(on.year + years, 1, 1), math.exp(-rate * ((dt.date(on.year + years, 1, 1) - on).days / 365.0)))
        for years in (2, 10, 30)
    ]
    return hlx.curves.DiscountCurve(on, pillars)


class Prices:
    """A data source that publishes clean prices by identifier and nothing
    else, keeping every demand and date it was asked."""

    def __init__(self, prices):
        self.prices = dict(prices)
        self.asked = []

    def fetch(self, demand, as_of):
        self.asked.append((demand, as_of))
        return hlx.MarketData(
            bond_quotes=[(i, as_of, self.prices[i], "clean") for i in demand.bond_quotes if i in self.prices]
        )


class QuotingDesk(Desk):
    """A security source that answers a clean price beside each static where
    it is asked for quotes."""

    def __init__(self, answers, price=98.5):
        super().__init__(answers)
        self.price = price

    def securities(self, ask):
        statics = super().securities(ask)
        if ask.quotes_as_of is None:
            return statics
        return hlx.SecurityAnswer(
            statics, [(i, ask.quotes_as_of, self.price, "clean") for i in statics]
        )


def curves_on(on=AS_OF, prices=None):
    market = hlx.MarketContext(on).with_discount("USD", flat_usd(on))
    return market.with_data_source(prices) if prices is not None else market.with_data_source(None)


def test_static_and_quote_arrive_from_one_source_call():
    prices, desk = Prices({}), QuotingDesk({UST: ust()})
    filled = curves_on(prices=prices).with_securities_from([UST], desk)
    assert filled.security(UST) == ust()
    assert filled.bond_quote(UST) == (98.5, hlx.bonds.BondMeasure.CleanPrice) and filled.has("security-spread", UST)
    assert len(desk.asks) == 1 and prices.asked == [], "the market-data port is not called"
    assert filled.last_fetch().to_dict() == {
        "family": ["bond_quote"], "key": [UST], "status": ["answered"], "reason": [""],
    }


def test_a_security_answer_reads_back_what_it_was_given():
    answer = hlx.SecurityAnswer({UST: ust()}, [(UST, AS_OF, 98.5, "clean")])
    assert answer.securities == {UST: ust()}
    assert answer.bond_quotes.to_dict() == {
        "id": [UST], "value": [98.5], "measure": ["clean"], "observed": [AS_OF],
    }
    assert len(hlx.SecurityAnswer({}).bond_quotes) == 0
    with pytest.raises(TypeError, match="BondSpec"):
        hlx.SecurityAnswer({UST: "not a specification"})


def test_a_source_answering_only_statics_still_yields_quotes():
    prices, desk = Prices({UST: 98.5}), Desk({UST: ust()})
    filled = curves_on(prices=prices).with_securities_from([UST], desk)
    assert filled.bond_quote(UST) == (98.5, hlx.bonds.BondMeasure.CleanPrice) and filled.has("security-spread", UST)
    assert (len(desk.asks), len(prices.asked)) == (1, 1)
    assert prices.asked[0][0].bond_quotes == [UST]


def test_the_quote_is_for_the_markets_date():
    past = dt.date(2026, 9, 1)
    prices, desk = Prices({UST: 97.25}), Desk({UST: ust()})
    filled = curves_on(past, prices).with_securities_from([UST], desk)
    assert desk.asks[0].quotes_as_of == past
    assert prices.asked[0][1] == past and prices.asked[0][0].as_of == past
    assert filled.bond_quote(UST) == (97.25, hlx.bonds.BondMeasure.CleanPrice)


def test_quotes_are_declined():
    prices, desk = Prices({UST: 98.5}), QuotingDesk({UST: ust()})
    filled = curves_on(prices=prices).with_securities_from([UST], desk, quotes=False)
    assert filled.security(UST) == ust() and filled.try_bond_quote(UST) is None
    assert desk.asks[0].quotes_as_of is None and prices.asked == []
    assert len(filled.last_fetch()) == 0


def test_an_undated_market_fills_statics_only():
    prices, desk = Prices({UST: 98.5}), QuotingDesk({UST: ust()})
    filled = hlx.MarketContext().with_data_source(prices).with_securities_from([UST], desk)
    assert filled.security(UST) == ust()
    assert desk.asks[0].quotes_as_of is None and prices.asked == []


def test_an_unanswered_quote_does_not_lose_the_static():
    other = "US0000000005"
    spec = hlx.bonds.BondSpec(
        other, "USD", "2023-11-15", "2033-11-15", coupon=0.045, frequency="6M", day_count="ACT/ACT.ICMA"
    )
    prices, desk = Prices({UST: 98.5}), Desk({UST: ust(), other: spec})
    filled = curves_on(prices=prices).with_securities_from([UST, other], desk)
    assert securities_of(filled) == sorted([UST, other])
    assert filled.bond_quote(UST) == (98.5, hlx.bonds.BondMeasure.CleanPrice) and filled.try_bond_quote(other) is None
    assert filled.last_fetch().to_dict() == {
        "family": ["bond_quote", "bond_quote"],
        "key": [UST, other],
        "status": ["answered", "missing"],
        "reason": ["", "not answered"],
    }


def test_a_quote_without_its_discount_curve_is_reported():
    prices, desk = Prices({UST: 98.5}), Desk({UST: ust()})
    no_curve = hlx.MarketContext(AS_OF).with_data_source(prices)
    filled = no_curve.with_securities_from([UST], desk)
    assert filled.security(UST) == ust() and filled.try_bond_quote(UST) is None
    assert not filled.has("discount", "USD"), "no curve is fetched"
    report = filled.last_fetch().to_dict()
    assert (report["family"], report["key"], report["status"]) == (["bond_quote"], [UST], ["unbound"])
    assert "discount(USD)" in report["reason"][0]


# --- A specification states issuer calls at a fixed price --------------------

PAR_CALL = dt.date(2033, 8, 15)


def test_a_par_call_is_stated_and_read_back():
    spec = ust(calls=[(PAR_CALL, 100.0)])
    assert spec.calls == [(PAR_CALL, 100.0)]
    held = hlx.MarketContext(AS_OF).with_securities([spec]).security(UST)
    assert held == spec and held.calls == [(PAR_CALL, 100.0)]
    assert "calls=[(datetime.date(2033, 8, 15), 100.0)]" in repr(spec)


def test_a_bullet_states_no_calls():
    assert ust().calls == []
    assert ust() != ust(calls=[(PAR_CALL, 100.0)])


def test_the_bond_is_the_bullet():
    of = hlx.bonds.BondSpec.of
    assert of(UST, ust(calls=[(PAR_CALL, 100.0)]).to_bond()) == of(UST, ust().to_bond())


@pytest.mark.parametrize("date", ["2033-11-15", "2034-01-01", "2023-11-15", "2020-01-01"])
def test_a_call_outside_the_bonds_life_is_refused(date):
    with pytest.raises(ValueError, match=UST):
        ust(calls=[(date, 100.0)]).to_bond()


def test_calls_out_of_order_are_refused():
    with pytest.raises(ValueError, match=UST):
        ust(calls=[("2032-01-01", 100.0), ("2031-01-01", 100.0)]).to_bond()


def test_a_specification_with_calls_survives_saving():
    spec = ust(calls=[("2031-11-15", 101.0), (PAR_CALL, 100.0)])
    assert pickle.loads(pickle.dumps(spec)) == spec


# --- A specification states a switch to floating -----------------------------

SWITCH = {"date": dt.date(2032, 11, 15), "index": "USD-SOFR", "margin": 0.0128}


def test_a_switch_is_stated_and_read_back():
    spec = ust(switch=SWITCH)
    assert spec.switch == SWITCH
    held = hlx.MarketContext(AS_OF).with_securities([spec]).security(UST)
    assert held == spec and held.switch == SWITCH
    assert held.maturity == dt.date(2033, 11, 15), "the real maturity"
    assert 'switch={"date": datetime.date(2032, 11, 15), "index": "USD-SOFR", "margin": 0.0128}' in repr(spec)


def test_a_fixed_bond_states_no_switch():
    assert ust().switch is None
    assert ust() != ust(switch=SWITCH)


def test_a_switch_survives_saving():
    spec = ust(switch=SWITCH)
    assert pickle.loads(pickle.dumps(spec)) == spec


def test_a_bond_with_a_switch_is_the_bullet_to_the_switch():
    of = hlx.bonds.BondSpec.of
    to_switch = hlx.bonds.BondSpec(
        UST, "USD", "2023-11-15", "2032-11-15",
        coupon=0.045, frequency="6M", day_count="ACT/ACT.ICMA",
    )
    bond = ust(switch=SWITCH).to_bond()
    assert of(UST, bond) == of(UST, to_switch.to_bond())
    assert bond.maturity() == dt.date(2032, 11, 15)


@pytest.mark.parametrize("date", ["2033-11-15", "2034-01-01", "2023-11-15", "2020-01-01"])
def test_a_switch_outside_the_bonds_life_is_refused(date):
    with pytest.raises(ValueError, match=UST):
        ust(switch={"date": date, "index": "USD-SOFR", "margin": 0.0128}).to_bond()


def test_a_switch_onto_an_unknown_index_is_refused_naming_it():
    with pytest.raises(ValueError, match="USD-NOPE"):
        ust(switch={"date": "2032-11-15", "index": "USD-NOPE", "margin": 0.0128})


@pytest.mark.parametrize("date", ["2032-11-15", "2033-05-15"])
def test_a_call_on_or_after_the_switch_is_refused(date):
    with pytest.raises(ValueError, match=UST):
        ust(switch=SWITCH, calls=[(date, 100.0)]).to_bond()


# --- A specification states a step-up coupon ---------------------------------

STEPS = [(dt.date(2028, 11, 15), 0.05), (dt.date(2030, 11, 15), 0.055)]


def test_coupon_steps_are_stated_and_read_back():
    spec = ust(coupon_steps=STEPS)
    assert spec.coupon_steps == STEPS
    held = hlx.MarketContext(AS_OF).with_securities([spec]).security(UST)
    assert held == spec and held.coupon_steps == STEPS
    assert "coupon_steps=[(datetime.date(2028, 11, 15), 0.05)," in repr(spec)
    assert ust().coupon_steps == [] and ust() != spec


def test_coupon_steps_survive_saving():
    spec = ust(coupon_steps=STEPS)
    assert pickle.loads(pickle.dumps(spec)) == spec
    assert hlx.bonds.BondSpec.of(UST, spec.to_bond()).coupon_steps == STEPS


@pytest.mark.parametrize(
    ("settle", "coupon"),
    [(dt.date(2026, 2, 1), 0.045), (dt.date(2029, 2, 1), 0.05), (dt.date(2031, 2, 1), 0.055)],
)
def test_accrued_is_at_the_current_periods_rate(settle, coupon):
    at = hlx.bonds.BondSpec(
        UST, "USD", "2023-11-15", "2033-11-15",
        coupon=coupon, frequency="6M", day_count="ACT/ACT.ICMA",
    )
    stepped = ust(coupon_steps=STEPS).to_bond()
    assert stepped.accrued(settle) == pytest.approx(at.to_bond().accrued(settle), abs=1e-12)


def test_a_step_up_bond_restates_its_steps():
    bond = ust(coupon_steps=STEPS).to_bond()
    assert hlx.bonds.BondSpec.of(UST, bond) == ust(coupon_steps=STEPS)


@pytest.mark.parametrize(
    "steps",
    [
        [("2023-11-15", 0.05)],
        [("2033-11-15", 0.05)],
        [("2030-11-15", 0.05), ("2028-11-15", 0.055)],
    ],
)
def test_coupon_steps_out_of_order_or_outside_the_life_are_refused(steps):
    with pytest.raises(ValueError, match=UST):
        ust(coupon_steps=steps).to_bond()


# --- A specification states a sinking fund -----------------------------------

FUND = [(dt.date(2030, 11, 15), 20.0), (dt.date(2031, 11, 15), 20.0)]


def test_a_sinking_fund_is_stated_and_read_back():
    spec = ust(sinking=FUND)
    assert spec.sinking == FUND
    held = hlx.MarketContext(AS_OF).with_securities([spec]).security(UST)
    assert held == spec and held.sinking == FUND
    assert "sinking=[(datetime.date(2030, 11, 15), 20.0)," in repr(spec)
    assert ust().sinking == [] and ust() != spec
    assert pickle.loads(pickle.dumps(spec)) == spec


def test_a_sinking_fund_amortises_the_bond():
    bond = ust(sinking=FUND).to_bond()
    assert bond.outstanding_fraction("2030-11-14") == 1.0
    assert bond.outstanding_fraction("2032-01-01") == pytest.approx(0.6, abs=1e-15)
    assert hlx.bonds.BondSpec.of(UST, bond) == ust(sinking=FUND)


@pytest.mark.parametrize(
    "fund",
    [
        [("2030-12-01", 20.0)],
        [("2033-11-15", 20.0)],
        [("2031-11-15", 20.0), ("2030-11-15", 20.0)],
        [("2030-11-15", 60.0), ("2031-11-15", 40.0)],
    ],
)
def test_a_sinking_fund_it_cannot_state_is_refused(fund):
    with pytest.raises(ValueError, match="sinking"):
        ust(sinking=fund).to_bond()
