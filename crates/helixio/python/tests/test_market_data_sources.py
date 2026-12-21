"""Fetching a market through a source, from Python.

A book's demand, one fetch, the market built from the
answer or every gap named; a source is any object with the right method; an
async source runs between `demand` and `with_market_data`.
An ingested calendar binds its code process-wide.
"""

import asyncio
import datetime
import subprocess
import sys
import textwrap
import threading
import warnings

import pytest

import helixio as hlx

from support import on

D = datetime.date
AS_OF = D(2026, 10, 2)
TENORS = ["1Y", "2Y", "3Y", "5Y", "10Y", "30Y"]


def swap(code, trade_date=AS_OF, rate=0.04):
    return hlx.templates.get(code).swap(trade_date).with_fixed_rate(rate).build()


def book(*trades, reporting=None):
    b = hlx.Book()
    for i, t in enumerate(trades):
        b = b.add(f"T{i}", t, 1.0)
    return b.reporting_in(reporting) if reporting else b


def strip(template, level, observed=AS_OF):
    return (template, observed, [(t, level + 0.0005 * i) for i, t in enumerate(TENORS)])


SWAPS_ONLY = [
    hlx.curves.RecipeSpec("USD", "USD", [("swaps", "USD-SOFR-OIS")], {"SOFR": "telescoping"}),
    hlx.curves.RecipeSpec(
        "EUR",
        "EUR",
        [("swaps", "EUR-ESTR-OIS")],
        {"ESTR": "telescoping", "EURIBOR": "EUR-EURIBOR-3M-IRS"},
    ),
]


class Desk:
    """Swaps-only recipes and the strips, prints and spots a desk publishes —
    a plain class, no helixio base. It counts its calls and keeps every demand
    it was asked; with `drift`, each call moves its levels a basis point."""

    def __init__(self, fixings=True, fx=True, strips=None, drift=False):
        self.calls = 0
        self.asked = []
        self.strips = strips or [
            strip("USD-SOFR-OIS", 0.040),
            strip("EUR-ESTR-OIS", 0.022),
            strip("EUR-EURIBOR-3M-IRS", 0.024),
        ]
        self.with_fixings = fixings
        self.with_fx_rates = fx
        self.drift = drift

    def recipes(self, ask):
        assert isinstance(ask, hlx.RecipeAsk)
        self.recipe_calls = getattr(self, "recipe_calls", 0) + 1
        return SWAPS_ONLY

    def fetch(self, demand, as_of):
        bump = 1e-4 * self.calls if self.drift else 0.0
        self.calls += 1
        self.asked.append(demand)
        wanted = set(demand.strips["template"])
        fixings = demand.fixings
        return hlx.MarketData(
            strips=[
                (t, min(observed, as_of), [(k, v + bump) for k, v in entries])
                for t, observed, entries in self.strips
                if t in wanted
            ],
            fixings=[
                (s, d, 0.0431 + (getattr(self, "restate", 0.0) * (self.calls - 1)))
                for s, d in zip(fixings["series"], fixings["date"])
            ]
            if self.with_fixings
            else [],
            fx=[("EUR/USD", as_of, 1.10)] if self.with_fx_rates and len(demand.fx) else [],
        )


def usd_eur_swap_book():
    return book(
        swap("USD-SOFR-OIS"),
        swap("USD-SOFR-OIS", D(2026, 6, 1), 0.041),
        swap("EUR-ESTR-OIS", rate=0.022),
        swap("EUR-EURIBOR-3M-IRS", rate=0.024),
        reporting="USD",
    )


def test_one_line_from_a_default_source_to_a_value():
    desk = Desk()
    hlx.set_data_source(desk)
    b = usd_eur_swap_book()
    value = b.npv(as_of=AS_OF)
    assert desk.calls == 1
    assert b.risk(as_of=AS_OF).npv() == value
    b.report(["npv"], as_of=AS_OF)
    assert desk.calls == 1, "a date already held asks nothing"
    assert b.market_context().as_of() == AS_OF
    assert set(b.last_fetch()["status"]) == {"answered"}


def test_two_threads_on_a_first_valuation_fetch_once():
    """A first valuation has to change the book: it fetches. Two threads
    asking at once fetch once between them, and each either gets the value
    or is told the book is in use; neither gets a wrong number. Once the
    date is held the book is only read, and any number of threads read it."""
    reference = usd_eur_swap_book()
    reference.attach_market(hlx.MarketContext(AS_OF).with_data_source(Desk()))
    value = reference.npv(as_of=AS_OF)

    desk = Desk()
    hlx.set_data_source(desk)
    b = usd_eur_swap_book()
    gate = threading.Barrier(2)
    seen = []

    def first():
        gate.wait()
        try:
            seen.append(b.npv(as_of=AS_OF))
        except RuntimeError as raised:
            seen.append(raised)

    threads = [threading.Thread(target=first) for _ in range(2)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    assert desk.calls == 1, "the date was fetched once"
    assert any(result == value for result in seen), seen
    for result in seen:
        assert result == value or "in use by another thread" in str(result), result

    after = []

    def read():
        try:
            after.append(b.report(["npv"], as_of=AS_OF).one("value"))
        except BaseException as raised:  # noqa: BLE001 - the test inspects it
            after.append(raised)

    threads = [threading.Thread(target=read) for _ in range(4)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    assert after == [value] * 4
    assert desk.calls == 1, "a date already held asks nothing"


def test_a_plain_class_is_a_source():
    desk = Desk()
    market = hlx.MarketContext(AS_OF).with_data_source(desk)
    b = usd_eur_swap_book()
    assert b.attach_market(market) is b
    assert desk.calls == 1
    b.npv()
    assert desk.calls == 1
    assert market.contents() == hlx.MarketContext(AS_OF).contents()


def test_a_second_date_is_fetched_and_kept_beside_the_first():
    desk = Desk()
    hlx.set_data_source(desk)
    b = usd_eur_swap_book()
    first = b.npv(as_of=AS_OF)
    b.npv(as_of=D(2026, 10, 5))
    assert desk.calls == 2
    assert b.market_context().dates() == [AS_OF, D(2026, 10, 5)]
    assert b.npv(as_of=AS_OF) == first
    assert desk.calls == 2


def test_a_trade_added_later_fetches_only_its_own_gap():
    desk = Desk()
    hlx.set_data_source(desk)
    b = book(swap("USD-SOFR-OIS"), reporting="USD")
    b.npv(as_of=AS_OF)
    more = b.add("EUR", swap("EUR-ESTR-OIS", rate=0.022), 1.0)
    more.npv(as_of=AS_OF)
    assert desk.calls == 2
    assert sorted(set(desk.asked[-1].strips["template"])) == ["EUR-ESTR-OIS"]
    assert desk.asked[-1].fx == ["EUR/USD"]


def test_a_scenario_is_applied_after_the_fetch():
    desk = Desk()
    hlx.set_data_source(desk)
    b = book(swap("USD-SOFR-OIS"))
    up = b.under(hlx.Scenario("+1bp").shift("rate", 1e-4), as_of=AS_OF)
    assert desk.calls == 1
    dv01 = b.report([hlx.risk.rates.DV01], as_of=AS_OF)["value"][0]
    assert up.npv() - b.npv(as_of=AS_OF) == pytest.approx(dv01, rel=0.05)


def test_offline_values_what_it_holds_and_never_calls_a_source():
    desk = Desk()
    hlx.set_data_source(desk)
    offline = hlx.MarketContext(AS_OF).with_data_source(None)
    b = book(swap("USD-SOFR-OIS"))
    b.attach_market(offline)
    with pytest.raises(hlx.PricingError, match="T0"):
        b.npv()
    assert desk.calls == 0


def test_a_market_reads_its_source_back():
    desk = Desk()
    assert hlx.MarketContext(AS_OF).with_data_source(desk).data_source() is desk
    assert hlx.MarketContext(AS_OF).with_data_source(None).data_source() is None
    assert hlx.MarketContext(AS_OF).data_source() is None
    hlx.set_data_source(desk)
    assert hlx.MarketContext().data_source() is desk


def test_the_default_is_copied_when_a_market_is_built():
    first, second = Desk(), Desk()
    hlx.set_data_source(first)
    market = hlx.MarketContext(AS_OF)
    hlx.set_data_source(second)
    b = book(swap("USD-SOFR-OIS"))
    b.attach_market(market)
    assert (first.calls, second.calls) == (1, 0)


def test_attaching_a_market_is_in_place_and_no_with_mutates():
    assert [n for n in dir(hlx.Book) if n.startswith("with_")] == []
    doc = hlx.Book.attach_market.__doc__
    assert "in place" in doc and "fetch" in doc
    b = hlx.Book()
    assert b.attach_market(hlx.MarketContext(AS_OF).with_data_source(None)) is b
    assert b.market_context() is not None


def test_attaching_a_market_chains_off_the_book_it_was_built_on():
    market = hlx.MarketContext(AS_OF).with_data_source(None)
    b = hlx.Book().add("SWAP-001", swap("USD-SOFR-OIS"), 1.0).attach_market(market)
    assert len(b) == 1 and b.market_context() == market


def test_a_same_day_refetch_is_explained_and_across_days_takes_the_carry():
    desk = Desk(drift=True)
    hlx.set_data_source(desk)
    b = book(swap("USD-SOFR-OIS"))
    before = b.npv(as_of=AS_OF)
    report = b.explain_pnl(AS_OF, AS_OF)
    after = b.npv(as_of=AS_OF)
    assert desk.calls == 2 and after != before
    assert sum(report.records()["value"]) == pytest.approx(after - before, abs=1e-6)
    later = b.explain_pnl(AS_OF, D(2026, 10, 5))
    assert desk.calls == 3
    assert list(later.records()["axis"])[:2] == ["cash", "carry"]
    assert later.after() == b.npv(as_of=D(2026, 10, 5))
    assert later.explained() == pytest.approx(later.actual(), abs=1e-6)
    with pytest.raises(ValueError, match="explain_pnl"):
        b.predicted_pnl(AS_OF, D(2026, 10, 5))


def test_a_sensitivity_kind_is_refused_by_name():
    with pytest.raises(ValueError, match="recovery_quote_held"):
        book(swap("USD-SOFR-OIS")).credit_bumps("vega")


def test_the_demand_is_a_table_a_source_can_read():
    market = hlx.MarketContext(AS_OF).with_recipes_from(usd_eur_swap_book(), Desk())
    demand = market.demand(usd_eur_swap_book())
    assert isinstance(demand, hlx.Demand)
    assert sorted(set(demand.strips["template"])) == [
        "EUR-ESTR-OIS",
        "EUR-EURIBOR-3M-IRS",
        "USD-SOFR-OIS",
    ]
    assert set(demand.fixings["series"]) == {"USD-SOFR"}
    assert demand.fx == ["EUR/USD"]
    assert demand.reporting == "USD"
    assert demand.keys == ["EUR", "USD"]
    assert len(demand.unresolved) == 0


def test_an_async_source_works_through_the_split():
    class AsyncDesk(Desk):
        async def fetch(self, demand, as_of):
            await asyncio.sleep(0)
            return Desk.fetch(self, demand, as_of)

    source = AsyncDesk()

    async def run():
        market = hlx.MarketContext(AS_OF).with_recipes_from(usd_eur_swap_book(), source)
        demand = market.demand(usd_eur_swap_book())
        data = await source.fetch(demand, AS_OF)
        return market.with_market_data(demand, data)

    split = usd_eur_swap_book()
    split.attach_market(asyncio.run(run()))
    assert source.calls == 1, "installing the built market fetches nothing more"
    sync = usd_eur_swap_book()
    sync.attach_market(hlx.MarketContext(AS_OF).with_data_source(Desk()))
    assert split.npv() == sync.npv()


def test_an_async_fetch_reached_by_a_verb_is_refused_naming_the_split():
    class AsyncDesk(Desk):
        async def fetch(self, demand, as_of):
            return Desk.fetch(self, demand, as_of)

    hlx.set_data_source(AsyncDesk())
    with warnings.catch_warnings():
        warnings.simplefilter("error", RuntimeWarning)
        with pytest.raises(hlx.SourceError, match="with_market_data") as caught:
            usd_eur_swap_book().npv(as_of=AS_OF)
    assert "demand" in str(caught.value)


def test_a_raising_source_is_a_source_error_naming_its_type():
    class Flaky(Desk):
        def fetch(self, demand, as_of):
            raise ConnectionError("503 from the vendor")

    hlx.set_data_source(Flaky())
    with pytest.raises(hlx.SourceError, match="Flaky") as caught:
        usd_eur_swap_book().npv(as_of=AS_OF)
    assert "503" in str(caught.value)
    assert isinstance(caught.value, hlx.MarketDataError)


def test_every_gap_arrives_in_one_snapshot_error():
    desk = Desk(
        fixings=False,
        fx=False,
        strips=[strip("USD-SOFR-OIS", 0.04), strip("EUR-EURIBOR-3M-IRS", 0.024)],
    )
    hlx.set_data_source(desk)
    b = usd_eur_swap_book()
    with pytest.raises(hlx.SnapshotError) as caught:
        b.npv(as_of=AS_OF)
    gaps = caught.value.gaps.to_dict()
    assert set(gaps["family"]) == {"strip", "fixing", "fx"}
    assert any("EUR-ESTR-OIS" in k for k in gaps["key"])
    assert isinstance(caught.value, hlx.MarketDataError)
    report = b.last_fetch().to_dict()
    assert "missing" in report["status"] and "answered" in report["status"]


def test_a_mark_from_the_future_is_refused():
    class Ahead(Desk):
        def fetch(self, demand, as_of):
            self.calls += 1
            return hlx.MarketData(strips=[strip("USD-SOFR-OIS", 0.04, observed=D(2026, 10, 5))])

    hlx.set_data_source(Ahead())
    with pytest.raises(hlx.SnapshotError, match="2026-10-05"):
        book(swap("USD-SOFR-OIS")).npv(as_of=AS_OF)


def test_a_source_recipe_is_used_and_the_callers_recipes_win():
    usd = book(swap("USD-SOFR-OIS"))
    bare = hlx.MarketContext(AS_OF)
    # The shipped USD recipe wants deposits, the policy path and futures too.
    assert len(bare.demand(usd).strips) > 1
    usd.attach_market(bare.with_data_source(Desk()))
    built = usd.market_context()
    assert built.recipe("USD").discount_segments().to_dict()["template"] == ["USD-SOFR-OIS"]

    class Other:
        def recipes(self, ask):
            return [hlx.curves.RecipeSpec("USD", "USD", [("deposit", "USD-SOFR-DEPO")])]

    # A market already carrying a USD recipe keeps it over a second source's.
    kept = built.with_recipes_from(usd, Other())
    assert kept.recipe("USD").discount_segments().to_dict()["template"] == ["USD-SOFR-OIS"]


def test_an_invalid_source_recipe_is_refused_before_fetch():
    class Bad(Desk):
        def recipes(self, ask):
            return [hlx.curves.RecipeSpec("USD", "USD", [("swaps", "USD-NOPE-OIS")])]

    desk = Bad()
    hlx.set_data_source(desk)
    with pytest.raises(hlx.SnapshotError, match="USD-NOPE-OIS"):
        book(swap("USD-SOFR-OIS")).npv(as_of=AS_OF)
    assert desk.calls == 0


# --- the market's dates ------------------------------------------------------------


def test_an_undated_market_holds_reference_data_only():
    m = hlx.MarketContext()
    assert m.as_of() is None and m.dates() == []
    assert "undated" in repr(m)
    curve = hlx.curves.DiscountCurve.flat(AS_OF, 0.04)
    with pytest.raises(ValueError, match="no date"):
        m.with_discount("USD", curve)
    dated = m.on(AS_OF).with_discount("USD", curve)
    assert dated.on(D(2026, 10, 5)).dates() == [AS_OF, D(2026, 10, 5)]
    assert dated.on(D(2026, 10, 5)).on(AS_OF) == dated


def test_a_later_print_is_invisible_to_an_earlier_date():
    sofr = book(swap("USD-SOFR-OIS", D(2026, 6, 1), 0.041))
    curve = hlx.curves.DiscountCurve.flat(D(2026, 10, 1), 0.04)
    base = (
        hlx.MarketContext(D(2026, 10, 1))
        .with_discount("USD", curve)
        .with_projection("USD-SOFR", curve)
    )
    prints = [("USD-SOFR", D(2026, 6, 1) + datetime.timedelta(n), 0.043) for n in range(123)]
    later = [("USD-SOFR", D(2026, 10, 2), 0.5)]
    assert on(sofr, base.with_fixings(prints)).npv() == on(sofr, base.with_fixings(prints + later)).npv()


def test_a_recipe_spec_round_trips_and_refuses_by_key():
    shipped = hlx.MarketContext(AS_OF).recipe("USD")
    assert str(hlx.curves.RecipeSpec.of("USD", shipped).to_recipe()) == str(shipped)
    with pytest.raises(ValueError, match="USD-EUR-FXSWAP"):
        hlx.curves.RecipeSpec("USD", "USD", [("deposit", "USD-EUR-FXSWAP")]).to_recipe()
    with pytest.raises(ValueError, match="recipe role"):
        hlx.curves.RecipeSpec("USD", "USD", [("bogus", "USD-SOFR-OIS")])


def test_market_data_reads_back_as_tables():
    data = hlx.MarketData(
        strips=[("USD-SOFR-OIS", AS_OF, [("5Y", 0.04), (D(2031, 10, 6), 0.041)])],
        fixings=[("USD-SOFR", D(2026, 10, 1), 0.043)],
        fx=[("EURUSD", AS_OF, 1.1)],
    )
    assert data.strips.to_dict()["locator"] == ["5Y", "2031-10-06"]
    # A rate future's pillar may state its convexity adjustment; the listing
    # shows it, and NaN where a pillar states none.
    futures = hlx.MarketData(
        strips=[("USD-SOFR-3M-FUT", AS_OF, [("SEP27", 96.00, 0.00005), ("DEC27", 95.95)])]
    ).strips.to_dict()
    assert futures["value"] == [96.00, 95.95]
    assert futures["convexity"][0] == 0.00005 and futures["convexity"][1] != futures["convexity"][1]
    swaps = data.strips.to_dict()["convexity"]
    assert all(c != c for c in swaps)
    with pytest.raises(TypeError, match="convexity"):
        hlx.MarketData(strips=[("USD-SOFR-OIS", AS_OF, [("5Y",)])])
    assert data.fx.to_dict()["pair"] == ["EUR/USD"]
    with pytest.raises(ValueError):
        hlx.MarketData(fx=[("EUREUR", AS_OF, 1.0)])


def test_a_new_calendar_code_is_ingested_and_listed():
    class Calendars:
        def calendars(self):
            return [hlx.dates.CalendarSpec("XPYT", [D(2026, 3, 2)], weekend=["Friday", "Saturday"])]

    hlx.dates.ingest_calendars(Calendars())
    assert "XPYT" in hlx.dates.ingested_calendars()
    cal = hlx.Calendar("XPYT")
    assert not cal.is_business_day(D(2026, 3, 2))
    assert not cal.is_business_day(D(2026, 10, 9))  # a Friday
    assert cal.is_business_day(D(2026, 10, 11))  # a Sunday
    with pytest.raises(ValueError, match="reserved"):
        hlx.dates.ingest_calendars([hlx.dates.CalendarSpec("EVERYDAY", [])])


def test_an_override_reaches_a_template_drafted_afterwards():
    # The override is process-wide, so it runs in a process of its own.
    script = textwrap.dedent(
        """
        import datetime
        import helixio as hlx
        D = datetime.date
        sofr = hlx.templates.get("USD-SOFR-OIS")
        assert sofr.spot_date(D(2026, 11, 24)) == D(2026, 11, 27)
        class Desk:
            def calendars(self):
                base = hlx.Calendar("USNY.SOFR")
                days = [D(2026, 1, 1) + datetime.timedelta(n) for n in range(365 * 2)]
                closed = [d for d in days if not base.is_business_day(d) and d.weekday() < 5]
                return [hlx.dates.CalendarSpec("USNY.SOFR", closed + [D(2026, 11, 27)])]
        hlx.dates.ingest_calendars(Desk())
        assert hlx.dates.ingested_calendars() == ["USNY.SOFR"]
        assert hlx.templates.get("USD-SOFR-OIS").spot_date(D(2026, 11, 24)) == D(2026, 11, 30)
        assert sofr.spot_date(D(2026, 11, 24)) == D(2026, 11, 27)
        print("ok")
        """
    )
    run = subprocess.run([sys.executable, "-c", script], capture_output=True, text=True)
    assert run.returncode == 0, run.stderr
    assert run.stdout.strip() == "ok"


def test_the_new_refusals_sit_under_market_data_error():
    for cls in (hlx.SourceError, hlx.SnapshotError):
        assert cls.__bases__ == (hlx.MarketDataError,)
        assert cls.__module__ == "helixio"
        assert cls.__name__ in hlx.__all__


# --- the fetch in halves, what was known when, recipes per date --------------------


def test_an_async_fetch_through_the_halves_equals_the_sync_one():
    class AsyncDesk(Desk):
        async def recipes_async(self, ask):
            await asyncio.sleep(0)
            return Desk.recipes(self, ask)

        async def fetch_async(self, demand, as_of):
            await asyncio.sleep(0)
            return Desk.fetch(self, demand, as_of)

    source = AsyncDesk()

    async def run(b):
        ask = b.recipe_ask(as_of=AS_OF)
        specs = await source.recipes_async(ask) if ask is not None else []
        demand = b.market_data_demand(as_of=AS_OF, recipes=specs)
        data = await source.fetch_async(demand, AS_OF) if demand.asks() else hlx.MarketData()
        b.install_market_data(demand, data)

    halves = usd_eur_swap_book()
    halves.attach_market(hlx.MarketContext(AS_OF).with_data_source(None))
    asyncio.run(run(halves))
    sync = usd_eur_swap_book()
    sync.attach_market(hlx.MarketContext(AS_OF).with_data_source(Desk()))
    assert halves.npv() == sync.npv()
    assert halves.last_fetch().to_rows() == sync.last_fetch().to_rows()
    assert halves.market_context() == sync.market_context()


def test_a_held_date_asks_nothing_of_the_halves():
    b = usd_eur_swap_book()
    b.attach_market(hlx.MarketContext(AS_OF).with_data_source(Desk()))
    report = b.last_fetch().to_rows()
    assert b.recipe_ask(as_of=AS_OF) is None
    demand = b.market_data_demand(as_of=AS_OF)
    assert not demand.asks()
    b.install_market_data(demand, hlx.MarketData())
    assert b.last_fetch().to_rows() == report


def test_a_restatement_reaches_the_later_date_only():
    desk = Desk()
    desk.restate = 0.0001
    hlx.set_data_source(desk)
    b = book(swap("USD-SOFR-OIS", D(2026, 6, 1), 0.041))
    first = b.npv(as_of=AS_OF)
    b.npv(as_of=D(2026, 10, 5))
    history = b.market_context().fixing_history().to_dict()
    july = [
        (k, src, v)
        for i, d, k, src, v in zip(
            history["index"], history["date"], history["known_on"], history["source"], history["value"]
        )
        if i == "USD-SOFR" and d == D(2026, 7, 1)
    ]
    assert july == [(AS_OF, "fetched", 0.0431), (D(2026, 10, 5), "fetched", 0.0432)]
    assert b.npv(as_of=AS_OF) == first
    early = b.market_context().on(AS_OF).fixings().to_dict()
    assert early["value"][early["date"].index(D(2026, 7, 1))] == 0.0431


def test_an_unchanged_print_is_asked_once_on_the_later_date():
    """A later date asks again for the prints an earlier one learnt. Returned
    unchanged, they are checked: no verb on the later date fetches again."""
    desk = Desk()
    hlx.set_data_source(desk)
    b = book(swap("USD-SOFR-OIS", D(2026, 6, 1), 0.041))
    later = D(2026, 10, 5)
    b.explain_pnl(AS_OF, later)
    assert desk.calls == 2, "one fetch per date"
    asked = desk.asked[-1].fixings
    assert any(day < AS_OF for day in asked["date"]), "the later date asked again for the earlier prints"
    value = b.npv(as_of=later)
    b.report(["NPV", "DV01"], as_of=later)
    b.report(["NPV"], as_of=later)
    b.npv(as_of=AS_OF)
    assert desk.calls == 2, "neither date asks the source again"
    assert b.npv(as_of=later) == value
    history = b.market_context().fixing_history().to_dict()
    july = [
        (k, src, v)
        for i, d, k, src, v in zip(
            history["index"], history["date"], history["known_on"], history["source"], history["value"]
        )
        if i == "USD-SOFR" and d == D(2026, 7, 1)
    ]
    assert july == [(AS_OF, "fetched", 0.0431)], "an unchanged print adds no version"


def test_a_market_read_back_asks_once_and_then_no_more():
    import pickle

    desk = Desk()
    hlx.set_data_source(desk)
    b = book(swap("USD-SOFR-OIS", D(2026, 6, 1), 0.041))
    later = D(2026, 10, 5)
    b.npv(as_of=AS_OF)
    value = b.npv(as_of=later)
    desk.asked.clear()
    back = pickle.loads(pickle.dumps(b))
    source = back.market_context().data_source()
    assert source.calls == 2
    assert back.npv(as_of=later) == value
    assert source.calls == 3, "what a fetch confirmed is not saved, so the market read back asks once"
    assert not len(source.asked[-1].strips), "for the prints alone"
    back.npv(as_of=later)
    back.report(["NPV"], as_of=later)
    assert source.calls == 3


def test_source_recipes_are_held_per_date_and_not_asked_again():
    class Versioned(Desk):
        def recipes(self, ask):
            self.recipe_calls = getattr(self, "recipe_calls", 0) + 1
            if ask.as_of < D(2026, 10, 5):
                return SWAPS_ONLY
            return [
                hlx.curves.RecipeSpec("USD", "USD", [("swaps", "USD-SOFR-OIS")], {"SOFR": "USD-SOFR-OIS"}),
                SWAPS_ONLY[1],
            ]

    desk = Versioned()
    hlx.set_data_source(desk)
    b = book(swap("USD-SOFR-OIS"))
    b.npv(as_of=AS_OF)
    later = b.add("S", swap("USD-SOFR-OIS", D(2026, 6, 1), 0.041), 1.0)
    later.npv(as_of=AS_OF)
    assert desk.recipe_calls == 1, "a top-up at a date already asked sends no recipes request"
    later.npv(as_of=D(2026, 10, 5))
    assert desk.recipe_calls == 2
    m = later.market_context()
    at = lambda day: m.on(day).recipe("USD").discount_segments().to_dict()["template"]
    assert at(AS_OF) == ["USD-SOFR-OIS"] and at(D(2026, 10, 5)) == ["USD-SOFR-OIS"]
    assert str(m.on(AS_OF).recipe("USD")) != str(m.on(D(2026, 10, 5)).recipe("USD"))


def test_a_pin_outranks_a_fetched_print():
    hlx.set_data_source(Desk())
    b = book(swap("USD-SOFR-OIS", D(2026, 6, 1), 0.041))
    b.npv(as_of=AS_OF)
    market = b.market_context()
    pinned = market.with_fixings([("USD-SOFR", D(2026, 7, 1), 0.05)])
    view = pinned.fixings().to_dict()
    assert view["value"][view["date"].index(D(2026, 7, 1))] == 0.05
    history = pinned.fixing_history().to_dict()
    assert "pinned" in history["source"] and "fetched" in history["source"]


def test_a_failed_date_leaves_an_offline_book_as_it_was(book, market):
    b = book.through(hlx.Lens.all())
    b.attach_market(market)
    first = b.npv()
    with pytest.raises(hlx.PricingError):
        b.npv(as_of=datetime.date(2026, 6, 1))
    assert b.npv() == first
    assert b.market_context().as_of() == market.as_of()


def test_a_source_exception_is_the_cause_and_an_interrupt_is_not_wrapped():
    class Raising(Desk):
        def __init__(self, raised):
            super().__init__()
            self.raised = raised

        def fetch(self, demand, as_of):
            raise self.raised

    hlx.set_data_source(Raising(KeyError("SOFR")))
    with pytest.raises(hlx.SourceError) as caught:
        usd_eur_swap_book().npv(as_of=AS_OF)
    assert isinstance(caught.value.__cause__, KeyError)
    hlx.set_data_source(Raising(KeyboardInterrupt()))
    with pytest.raises(KeyboardInterrupt):
        usd_eur_swap_book().npv(as_of=AS_OF)


def test_a_failed_fetch_leaves_the_sourced_book_where_it_was():
    class OneDay(Desk):
        """Answers its own date; every key a gap on any other."""

        def fetch(self, demand, as_of):
            if as_of == AS_OF:
                return Desk.fetch(self, demand, as_of)
            return Desk(fixings=False, fx=False, strips=[strip("EUR-ESTR-OIS", 0.02)]).fetch(
                demand, as_of
            )

    hlx.set_data_source(OneDay())
    b = book(swap("USD-SOFR-OIS"))
    value = b.npv(as_of=AS_OF)
    with pytest.raises(hlx.SnapshotError):
        b.npv(as_of=AS_OF + datetime.timedelta(days=1))
    market = b.market_context()
    assert market.as_of() == AS_OF
    assert market.dates() == [AS_OF]
    assert b.npv() == value


def test_pinning_again_keeps_what_the_earlier_date_knew():
    sep29, sep30, oct1 = D(2026, 9, 29), D(2026, 9, 30), D(2026, 10, 1)
    market = (
        hlx.MarketContext(oct1)
        .with_fixings([("USD-SOFR", sep29, 0.0430), ("USD-SOFR", sep30, 0.0431)])
        .on(AS_OF)
        .with_fixings(
            [("USD-SOFR", sep29, 0.0430), ("USD-SOFR", sep30, 0.0435), ("USD-SOFR", oct1, 0.0432)]
        )
    )
    h = market.fixing_history().to_dict()
    rows = list(zip(h["date"], h["known_on"], h["value"]))
    assert rows == [(sep29, oct1, 0.0430), (sep30, oct1, 0.0431), (sep30, AS_OF, 0.0435), (oct1, AS_OF, 0.0432)]
    assert len(market.on(oct1).fixings().to_dict()["date"]) == 2


def test_a_date_is_fetched_explicitly_and_valued_without_another_call():
    desk = Desk()
    hlx.set_data_source(desk)
    b = book(swap("USD-SOFR-OIS"))
    b.fetch_market_data(as_of=AS_OF)
    assert desk.calls == 1
    assert set(b.last_fetch().to_dict()["status"]) == {"answered"}
    b.npv(as_of=AS_OF)
    assert desk.calls == 1
    # A failing explicit fetch raises and leaves the market where it was.
    later = AS_OF + datetime.timedelta(days=3)
    class Down:
        def fetch(self, demand, as_of):
            raise ConnectionError("503")

    desk_down = Down()
    b.attach_market(b.market_context().with_data_source(desk_down))
    with pytest.raises(hlx.SourceError):
        b.fetch_market_data(as_of=later)
    assert b.market_context().as_of() == AS_OF


def test_a_failed_install_undoes_the_move():
    hlx.set_data_source(Desk())
    b = book(swap("USD-SOFR-OIS"))
    b.npv(as_of=AS_OF)
    later = AS_OF + datetime.timedelta(days=3)
    demand = b.market_data_demand(as_of=later, recipes=[])
    assert b.market_context().as_of() == later
    with pytest.raises(hlx.SnapshotError):
        b.install_market_data(demand, hlx.MarketData())
    assert b.market_context().as_of() == AS_OF
    assert b.market_context().dates() == [AS_OF]


def test_a_swap_under_a_eur_csa_demands_the_one_curve_the_pair_is_solved_as():
    """USD under EUR is derived, so the
    demand asks for EUR under USD and its strips, never a USD-CSA-EUR strip."""
    trade = hlx.templates.get("USD-SOFR-OIS").swap(AS_OF).with_fixed_rate(0.04).with_csa("EUR").build()
    demand = hlx.MarketContext(AS_OF).demand(book(trade))
    assert demand.keys == ["EUR", "USD", "EUR-CSA-USD", "USD-CSA-EUR"]
    strips = demand.strips.to_dict()
    cross = sorted(t for k, t in zip(strips["key"], strips["template"]) if k == "EUR-CSA-USD")
    assert cross == ["EUR-USD-ESTR-SOFR-BASIS", "EUR-USD-FXSWAP"]
    assert "USD-CSA-EUR" not in strips["key"]


# --- Marks through the port, and a market's own fetch -------------------------------

ZN = "CBOT-ZN-2027-03"


def equity_option():
    return hlx.products.equity_option(
        "ACME", "USD", strike=100.0, expiry=D(2027, 1, 8), kind="call", quantity=1.0
    )


def future_option():
    return hlx.products.bond_future_option(
        ZN, D(2027, 2, 19), strike=111.0, currency="USD", kind="call",
        premium_style="paid", exercise="american",
    )


class MarkDesk(Desk):
    """The desk, also publishing a level for every equity spot and every
    future price a demand names — each where it holds one."""

    def __init__(self, spot=123.0, price=111.25, **kwargs):
        super().__init__(**kwargs)
        self.spot, self.price = spot, price

    def fetch(self, demand, as_of):
        data = super().fetch(demand, as_of)
        strips = data.strips.to_dict()
        by_template = {}
        for t, o, loc, v in zip(strips["template"], strips["observed"], strips["locator"], strips["value"]):
            by_template.setdefault((t, o), []).append((loc, v))
        fixings, fx = data.fixings.to_dict(), data.fx.to_dict()
        return hlx.MarketData(
            strips=[(t, o, entries) for (t, o), entries in by_template.items()],
            fixings=list(zip(fixings["series"], fixings["date"], fixings["value"])),
            fx=list(zip(fx["pair"], fx["observed"], fx["rate"])),
            equity_spots=[(n, as_of, self.spot) for n in demand.equity_spots]
            if self.spot is not None
            else [],
            future_prices=[(c, as_of, self.price) for c in demand.future_prices]
            if self.price is not None
            else [],
        )


def test_a_demand_names_the_marks_a_book_reads():
    market = hlx.MarketContext(AS_OF)
    demand = market.demand(book(equity_option(), future_option()))
    assert demand.equity_spots == ["ACME"]
    assert demand.future_prices == [ZN]
    assert demand.asks()
    assert not any("spot" in label or "future-price" in label for label in demand.out_of_scope)
    assert "equity-vol(ACME)" in demand.out_of_scope

    held = market.with_equity_spot("ACME", 100.0).with_future_price(ZN, 111.0)
    demand = held.demand(book(equity_option(), future_option()))
    assert demand.equity_spots == [] and demand.future_prices == []


def test_market_data_reads_back_its_marks():
    data = hlx.MarketData(
        equity_spots=[("ACME", AS_OF, 123.0)],
        future_prices=[(ZN, "2026-10-01", 111.25)],
    )
    assert data.equity_spots.to_dict() == {
        "name": ["ACME"], "price": [123.0], "observed": [AS_OF],
    }
    assert data.future_prices.to_dict() == {
        "contract": [ZN], "price": [111.25], "observed": [D(2026, 10, 1)],
    }
    assert "equity_spots=1" in repr(data) and "future_prices=1" in repr(data)
    empty = hlx.MarketData()
    assert len(empty.equity_spots) == 0 and len(empty.future_prices) == 0
    with pytest.raises(ValueError, match="ZN"):
        hlx.MarketData(future_prices=[("ZN", AS_OF, 111.25)])


def test_a_market_fetches_for_a_book_and_leaves_the_receiver_alone():
    desk = MarkDesk()
    receiver = hlx.MarketContext(AS_OF).with_data_source(desk)
    b = usd_eur_swap_book()
    built = receiver.fetch(b)
    assert desk.calls == 1 and desk.recipe_calls == 1
    assert receiver.contents() == [] and built.contents() != []
    assert b.market_context() is None, "the book is not touched"
    assert b.attach_market(built).npv() == usd_eur_swap_book().attach_market(built).npv()
    assert desk.calls == 1, "nothing was missing on the fetched market"
    assert built.fetch(b).contents() == built.contents()
    assert desk.calls == 1


def test_a_fetched_mark_is_the_markets_own():
    desk = MarkDesk()
    built = hlx.MarketContext(AS_OF).with_data_source(desk).fetch(
        book(equity_option(), future_option())
    )
    assert built.equity_spot("ACME") == 123.0
    assert built.has("equity_spot", "ACME") and built.has("future_price", ZN)
    assert ("future_price", ZN) in built.contents()
    assert desk.calls == 1
    assert desk.asked[0].equity_spots == ["ACME"] and desk.asked[0].future_prices == [ZN]


def test_a_market_fetches_explicit_keys_with_no_book():
    desk = MarkDesk()
    receiver = hlx.MarketContext(AS_OF).with_data_source(desk)
    keys = [("discount", "USD"), ("fx", "EUR/USD"), ("equity_spot", "ACME")]
    demand = receiver.demand_of(keys)
    assert set(demand.strips["key"]) == {"USD"} and demand.keys == ["USD"]
    assert demand.fx == ["EUR/USD"] and demand.equity_spots == ["ACME"]

    built = receiver.fetch(keys)
    assert desk.calls == 1
    assert all(built.has(kind, key) for kind, key in keys)
    assert receiver.contents() == []
    # Every row the fetched market lists under those kinds is a key it takes
    # back, and holding them all it asks nothing.
    fetchable = {"discount", "projection", "fx", "fixing", "equity_spot", "future_price"}
    rows = [row for row in built.contents() if row[0] in fetchable]
    assert built.fetch(rows).contents() == built.contents()
    assert desk.calls == 1

    # A held key is not asked again.
    more = built.fetch(keys + [("future_price", ZN)])
    assert desk.calls == 2
    asked = desk.asked[-1]
    assert asked.future_prices == [ZN]
    assert asked.fx == [] and asked.equity_spots == [] and len(asked.strips) == 0
    assert more.has("future_price", ZN)


def test_a_kind_no_source_serves_is_refused_before_any_call():
    desk = MarkDesk()
    market = hlx.MarketContext(AS_OF).with_data_source(desk)
    with pytest.raises(ValueError, match="swaption_vol"):
        market.fetch([("discount", "USD"), ("swaption_vol", "USD")])
    with pytest.raises(ValueError, match="swaption_vol"):
        market.demand_of([("swaption_vol", "USD")])
    with pytest.raises(ValueError, match="SERIES@YYYY-MM-DD"):
        market.fetch([("fixing", "USD-SOFR")])
    with pytest.raises(TypeError, match="Book"):
        market.fetch("discount")
    assert desk.calls == 0


def test_a_market_fetch_names_every_gap_in_a_gaps_table():
    desk = MarkDesk(spot=None, fixings=False, fx=False)
    market = hlx.MarketContext(AS_OF).with_data_source(desk)
    b = book(
        swap("USD-SOFR-OIS", D(2026, 6, 1), 0.041),
        swap("EUR-ESTR-OIS", rate=0.022),
        equity_option(),
        future_option(),
        reporting="USD",
    )
    with pytest.raises(hlx.SnapshotError) as caught:
        market.fetch(b)
    gaps = caught.value.gaps.to_dict()
    assert set(gaps["family"]) == {"fixing", "fx", "equity_spot"}
    assert gaps["key"][gaps["family"].index("equity_spot")] == "ACME"
    assert "equity_spot ACME" in str(caught.value)

    # The future price alone is missing: its family and key, as contents()
    # would list it.
    with pytest.raises(hlx.SnapshotError) as caught:
        hlx.MarketContext(AS_OF).with_data_source(MarkDesk(price=None)).fetch(
            [("future_price", ZN), ("equity_spot", "ACME")]
        )
    assert caught.value.gaps.to_dict() == {"family": ["future_price"], "key": [ZN]}


def test_a_market_with_no_source_reports_every_demanded_input_as_a_gap():
    desk = MarkDesk()
    hlx.set_data_source(desk)
    keys = [("discount", "USD"), ("fx", "EUR/USD"), ("equity_spot", "ACME"), ("future_price", ZN)]
    offline = hlx.MarketContext(AS_OF).with_data_source(None)
    with pytest.raises(hlx.SnapshotError) as caught:
        offline.fetch(keys)
    families = caught.value.gaps.to_dict()["family"]
    assert {"strip", "fx", "equity_spot", "future_price"} == set(families)
    assert desk.calls == 0
    hlx.set_data_source(None)
    with pytest.raises(hlx.SnapshotError):
        hlx.MarketContext(AS_OF).fetch(keys)


def test_a_mark_from_the_future_is_refused_naming_it_and_both_dates():
    class Ahead(MarkDesk):
        def fetch(self, demand, as_of):
            return hlx.MarketData(equity_spots=[("ACME", D(2026, 10, 5), 123.0)])

    with pytest.raises(hlx.SnapshotError) as caught:
        hlx.MarketContext(AS_OF).with_data_source(Ahead()).fetch([("equity_spot", "ACME")])
    message = str(caught.value)
    assert "equity_spot ACME" in message and "2026-10-05" in message and "2026-10-02" in message


def test_a_market_fetch_carries_the_sources_exception_as_its_cause():
    class Raising(Desk):
        def fetch(self, demand, as_of):
            raise ConnectionError("the vendor is down")

    market = hlx.MarketContext(AS_OF).with_data_source(Raising())
    for what in (usd_eur_swap_book(), [("discount", "USD")]):
        with pytest.raises(hlx.SourceError, match="Raising") as caught:
            market.fetch(what)
        assert isinstance(caught.value.__cause__, ConnectionError)
        assert not hasattr(caught.value, "gaps")


def test_a_books_fetch_report_lists_the_marks():
    desk = MarkDesk(price=None)
    b = book(equity_option(), future_option())
    with pytest.raises(hlx.SnapshotError) as caught:
        b.attach_market(hlx.MarketContext(AS_OF).with_data_source(desk))
    assert caught.value.gaps.to_dict() == {"family": ["future_price"], "key": [ZN]}
    report = b.last_fetch().to_dict()
    rows = set(zip(report["family"], report["key"], report["status"]))
    assert ("equity_spot", "ACME", "answered") in rows
    assert ("future_price", ZN, "missing") in rows


def test_a_fetched_market_with_marks_survives_a_pickle():
    import pickle

    desk = MarkDesk()
    built = hlx.MarketContext(AS_OF).with_data_source(desk).fetch(
        [("equity_spot", "ACME"), ("future_price", ZN)]
    )
    desk.asked.clear()  # the source is saved beside the market; a Demand is not picklable
    back = pickle.loads(pickle.dumps(built))
    assert back.equity_spot("ACME") == 123.0 and back.has("future_price", ZN)
    assert back.contents() == built.contents()


# --- Bond quotes through the port ---------------------------------------------

BOND_ID = "US0000000004"


def test_market_data_reads_back_its_bond_quotes():
    data = hlx.MarketData(bond_quotes=[(BOND_ID, AS_OF, 98.5, "clean"), (BOND_ID, "2026-10-01", 0.047, "Yield")])
    assert data.bond_quotes.to_dict() == {
        "id": [BOND_ID, BOND_ID],
        "value": [98.5, 0.047],
        "measure": ["clean", "yield"],
        "observed": [AS_OF, D(2026, 10, 1)],
    }
    assert "bond_quotes=2" in repr(data)
    assert len(hlx.MarketData().bond_quotes) == 0
    with pytest.raises(ValueError, match="mid"):
        hlx.MarketData(bond_quotes=[(BOND_ID, AS_OF, 98.5, "mid")])


def test_a_demand_names_the_quote_of_a_bond_whose_security_is_held():
    spec = hlx.bonds.BondSpec(
        BOND_ID, "USD", "2023-11-15", "2033-11-15", coupon=0.045, frequency="6M", day_count="ACT/ACT.ICMA"
    )
    bond = hlx.products.callable_bond(spec.to_bond(), [], security_spread=BOND_ID)
    held = hlx.MarketContext(AS_OF).with_securities([spec])
    demand = held.demand(book(bond))
    assert demand.bond_quotes == [BOND_ID] and demand.asks()
    assert not any("security-spread" in label for label in demand.out_of_scope)
    # With no security under the key, the curve is unresolved, naming the key.
    bare = hlx.MarketContext(AS_OF).demand(book(bond))
    assert bare.bond_quotes == []
    assert f"security-spread({BOND_ID})" in list(bare.unresolved["curve"])
    assert any(BOND_ID in reason for reason in bare.unresolved["reason"])


def test_a_missing_bond_quote_is_a_gap_in_its_own_family():
    class NoPrices(Desk):
        def fetch(self, demand, as_of):
            self.calls += 1
            return hlx.MarketData()

    spec = hlx.bonds.BondSpec(
        BOND_ID, "USD", "2023-11-15", "2033-11-15", coupon=0.045, frequency="6M", day_count="ACT/ACT.ICMA"
    )
    market = hlx.MarketContext(AS_OF).with_securities([spec]).with_data_source(NoPrices())
    with pytest.raises(hlx.SnapshotError) as caught:
        market.fetch([("bond_quote", BOND_ID)])
    assert caught.value.gaps.to_dict() == {"family": ["bond_quote"], "key": [BOND_ID]}
    assert f"bond_quote {BOND_ID}" in str(caught.value)


def test_a_bond_quote_from_the_future_is_refused_naming_it_and_both_dates():
    class Ahead(Desk):
        def fetch(self, demand, as_of):
            return hlx.MarketData(bond_quotes=[(BOND_ID, D(2026, 10, 5), 98.5, "clean")])

    spec = hlx.bonds.BondSpec(
        BOND_ID, "USD", "2023-11-15", "2033-11-15", coupon=0.045, frequency="6M", day_count="ACT/ACT.ICMA"
    )
    market = hlx.MarketContext(AS_OF).with_securities([spec]).with_data_source(Ahead())
    with pytest.raises(hlx.SnapshotError) as caught:
        market.fetch([("bond_quote", BOND_ID)])
    message = str(caught.value)
    assert f"bond_quote {BOND_ID}" in message and "2026-10-05" in message and "2026-10-02" in message

# --- A book's reporting currency ----------------------------------------------


class SterlingDesk:
    """Swaps-only recipes and strips for USD and GBP, and any spot asked for."""

    def __init__(self):
        self.calls = 0
        self.asked = []

    def recipes(self, ask):
        return [
            SWAPS_ONLY[0],
            hlx.curves.RecipeSpec("GBP", "GBP", [("swaps", "GBP-SONIA-OIS")], {"SONIA": "telescoping"}),
        ]

    def fetch(self, demand, as_of):
        self.calls += 1
        self.asked.append(demand)
        levels = {"USD-SOFR-OIS": 0.040, "GBP-SONIA-OIS": 0.035}
        return hlx.MarketData(
            strips=[strip(t, levels[t], as_of) for t in sorted(set(demand.strips["template"]))],
            fx=[(pair, as_of, 1.25) for pair in demand.fx],
        )


def sterling_book(reporting=None):
    return book(swap("GBP-SONIA-OIS", rate=0.03), reporting=reporting)


def test_a_book_reporting_in_a_currency_it_holds_no_trade_in_values_in_one_call():
    desk = SterlingDesk()
    hlx.set_data_source(desk)
    b = sterling_book("USD")
    value = b.npv(as_of=AS_OF)
    assert desk.calls == 1
    assert set(b.last_fetch()["status"]) == {"answered"}
    asked = desk.asked[0]
    assert asked.keys == ["GBP", "USD"] and asked.fx == ["GBP/USD"]
    assert sorted(set(asked.strips["template"])) == ["GBP-SONIA-OIS", "USD-SOFR-OIS"]
    # The sterling value at today's rate: the quoted spot carried back from its
    # settlement on the two curves, so near the quote and not equal to it.
    local = sterling_book().attach_market(b.market_context()).npv()
    assert value == pytest.approx(local * 1.25, rel=1e-3)
    assert value != local * 1.25


def test_a_market_fetched_for_the_book_holds_its_reporting_currencys_curve():
    desk = SterlingDesk()
    built = hlx.MarketContext(AS_OF).with_data_source(desk).fetch(sterling_book("USD"))
    assert built.has("discount", "USD") and built.has("discount", "GBP")
    assert desk.calls == 1
    # Holding the curve, the same book asks for nothing more.
    assert built.fetch(sterling_book("USD")).contents() == built.contents()
    assert desk.calls == 1


def test_a_book_reporting_in_its_own_currency_asks_for_its_own_curve_alone():
    for reporting in (None, "GBP"):
        desk = SterlingDesk()
        hlx.MarketContext(AS_OF).with_data_source(desk).fetch(sterling_book(reporting))
        assert desk.asked[0].keys == ["GBP"] and desk.asked[0].fx == []
