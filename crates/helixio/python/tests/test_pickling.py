"""Check that pickling preserves shared curves, calibration inputs, data sources and bitwise risk results."""

import datetime as dt
import pickle
import re
import sys
import zlib

import pytest

import helixio as hlx

import source_seam

if str(source_seam.EXAMPLES_DIR) not in sys.path:
    sys.path.insert(0, str(source_seam.EXAMPLES_DIR))

V = dt.date(2026, 1, 1)


def _trip(value):
    return pickle.loads(pickle.dumps(value))


def _state(value):
    return value.__reduce__()[1][0]


# A date saved as ISO text: a length byte of ten, then `YYYY-MM-DD`.
TEXT_DATE = re.compile(rb"\x0a\d{4}-\d\d-\d\d")


def _text_dates(value):
    """Count ISO dates that bypassed the day-number serializer."""
    return len(TEXT_DATE.findall(zlib.decompress(_state(value))))


def _calibrated():
    from market import MARKET_DATE, USD_SOFR_CLOSE

    calibration_instruments = hlx.calibration.par_calibration_instruments("USD-SOFR-OIS", MARKET_DATE, USD_SOFR_CLOSE["USD-SOFR-OIS"])
    market = hlx.MarketContext(MARKET_DATE).with_curve_helpers(calibration_instruments)
    swap = hlx.products.vanilla_swap(
        "USD", MARKET_DATE, MARKET_DATE + dt.timedelta(days=7 * 365),
        fixed_rate=0.04, index="USD-SOFR", notional=1e7,
        side="receiver",
    )
    return market, swap


def test_the_three_read_back_the_same_value():
    flat = hlx.curves.DiscountCurve.flat(V, 0.04)
    market = hlx.MarketContext(V).with_discount("USD", flat).with_projection("USD-SOFR", flat)
    swap = hlx.products.vanilla_swap(
        "USD", V, dt.date(2031, 1, 1), fixed_rate=0.03, index="USD-SOFR", notional=1e7, side="receiver"
    )
    book = hlx.Book().add("T", swap, 2.0).attach_market(market)

    assert _trip(market) == market
    assert _state(_trip(swap)) == _state(swap)
    assert _trip(swap).npv(market) == swap.npv(market)
    back = _trip(book)
    assert [(t.id, t.quantity) for t in back] == [("T", 2.0)]
    assert back.market_context() == market
    assert back.npv() == book.npv()
    assert "pickle" in hlx.__doc__ and "do not pickle" not in hlx.__doc__


@pytest.mark.parametrize("scheme", ["naturalcubic", "notaknotcubic"])
def test_a_shared_spline_keeps_its_market_and_risk_after_pickling(scheme):
    pillars = [("2027-01-01", 0.97), ("2029-01-01", 0.90),
               ("2031-01-01", 0.84), ("2036-01-01", 0.70)]
    curve = hlx.curves.DiscountCurve(V, pillars, scheme)
    market = hlx.MarketContext(V).with_discount("USD", curve).with_projection("USD-SOFR", curve)
    assert _trip(market) == market
    swap = hlx.products.vanilla_swap(
        "USD", V, dt.date(2031, 1, 1), fixed_rate=0.03, index="USD-SOFR", notional=1e7, side="receiver"
    )
    book = hlx.Book().add("T", swap).attach_market(market)
    measures = ["npv", "delta:rate:zero:ladder"]
    assert _trip(book).report(measures).to_rows() == book.report(measures).to_rows()


def test_a_calibrated_market_risks_the_same_after_the_trip():
    """The ladder a curve was solved from comes with it, filed under both of
    the curve's roles as one ladder: the par ladder reads the same rows."""
    market, swap = _calibrated()
    book = hlx.Book().add("T", swap).attach_market(market)
    back = _trip(book)
    assert back.market_context() == market
    assert _text_dates(book) == 0, "every date saved as its day number"
    measures = ["npv", "delta:rate:par:ladder:bp", "delta:rate:zero:ladder"]
    assert back.report(measures).to_rows() == book.report(measures).to_rows()
    par = back.report("delta:rate:par:ladder:bp")
    assert len(par) > 5 and any(v != 0.0 for v in par["value"]), "a ladder to read"


class Desk:
    """A data source a worker can be sent: a plain class, defined where both
    processes import it."""

    def __init__(self, name):
        self.name = name

    def fetch(self, demand, as_of):  # pragma: no cover - never fetched here
        raise LookupError(self.name)


def test_a_market_s_source_travels_with_it():
    market = hlx.MarketContext(V).with_data_source(Desk("london"))
    back = _trip(market)
    assert isinstance(back.data_source(), Desk) and back.data_source().name == "london"
    book = _trip(hlx.Book().attach_market(market))
    assert book.market_context().data_source().name == "london"
    assert _trip(hlx.MarketContext(V)).data_source() is None


# --- in a worker process -----------------------------------------------------

MEASURES = ["npv", "delta:rate:par:ladder:bp", "delta:rate:zero:ladder"]


def _value_there(book):
    """What a worker does with a book it is sent: value it, risk it, and hand
    back the report, the book and its source's name."""
    source = book.market_context().data_source()
    return book.report(MEASURES), book, source.name if source is not None else None


def test_a_book_sent_to_a_worker_process_values_and_risks_the_same():
    """A fresh interpreter — `spawn`, so nothing is inherited but what was
    pickled — values the book to the bit, the source travels and is imported
    there, and the report and book it hands back read back here."""
    import concurrent.futures
    import multiprocessing

    market, swap = _calibrated()
    sourced = market.with_data_source(Desk("london"))
    books = [
        hlx.Book().add("T", swap).attach_market(market),
        hlx.Book().add("T", swap, -3.0).attach_market(sourced),
    ]
    spawn = multiprocessing.get_context("spawn")
    with concurrent.futures.ProcessPoolExecutor(max_workers=2, mp_context=spawn) as pool:
        results = list(pool.map(_value_there, books))

    for book, (report, back, source) in zip(books, results):
        assert report.to_rows() == book.report(MEASURES).to_rows()
        assert [(t.id, t.quantity, _state(t.instrument)) for t in back] == [
            (t.id, t.quantity, _state(t.instrument)) for t in book
        ]
        assert back.market_context() == book.market_context()
    assert [source for _, _, source in results] == [None, "london"]


def test_a_source_pickle_cannot_save_fails_the_pickle():
    class Local(Desk):
        pass

    with pytest.raises((pickle.PicklingError, AttributeError), match="Local"):
        pickle.dumps(hlx.MarketContext(V).with_data_source(Local("here")))


def test_state_from_another_build_reports_both_builds():
    # Empty market with a mismatched version and format.
    state = bytes.fromhex(
        "7801e3cd48cdc9ac282ad62d2e492c491530d033d033345748cb2fca4d2c5130"
        "34623cb2248a010f000010d30b7e"
    )
    with pytest.raises(pickle.UnpicklingError) as error:
        hlx.MarketContext._from_state(state)
    assert "0.0.17 format 12" in str(error.value)
    assert f"{hlx.__version__} format 26" in str(error.value)


def test_format_13_market_reports_the_layout_change():
    # Empty market dated 2027-06-18 in format 13.
    state = bytes.fromhex(
        "7801e3cd48cdc9ac282ad62d2e492c49e537d033d4335048cb2fca4d2c5130"
        "34667cb3268a010f000006f90b77"
    )
    with pytest.raises(pickle.UnpicklingError) as error:
        hlx.MarketContext._from_state(state)
    assert "0.1.0 format 13" in str(error.value)
    assert f"{hlx.__version__} format 26" in str(error.value)


def test_compressed_state_must_be_exactly_one_complete_stream():
    market = hlx.MarketContext(V)
    state = _state(market)
    for suffix in (b"extra", state):
        with pytest.raises(pickle.UnpicklingError, match="trailing bytes"):
            hlx.MarketContext._from_state(state + suffix)
    # A missing checksum byte can leave all payload bytes available.
    with pytest.raises(pickle.UnpicklingError, match="not saved helixrs state"):
        hlx.MarketContext._from_state(state[:-1])
    assert hlx.MarketContext._from_state(state) == market


def test_bytes_that_are_not_saved_state_are_refused():
    with pytest.raises(pickle.UnpicklingError, match="not saved helixrs state"):
        hlx.MarketContext._from_state(b"not a market")
    raw = zlib.decompress(_state(hlx.MarketContext(V)))
    with pytest.raises(pickle.UnpicklingError, match="trailing bytes"):
        hlx.MarketContext._from_state(zlib.compress(raw + b"extra"))
    swap_state = _state(_calibrated()[1])
    with pytest.raises(pickle.UnpicklingError, match="does not read back"):
        hlx.MarketContext._from_state(swap_state)


# --- every engine object the examples build ----------------------------------

def _held(namespace):
    """Every market, instrument and book an example leaves in its namespace,
    one level into its lists, tuples and dicts."""
    out = []

    def visit(value, depth):
        if isinstance(value, (hlx.MarketContext, hlx.Instrument, hlx.Book)):
            out.append(value)
        elif depth and isinstance(value, (list, tuple)):
            for v in value:
                visit(v, depth - 1)
        elif depth and isinstance(value, dict):
            for v in value.values():
                visit(v, depth - 1)

    for name, value in namespace.items():
        if not name.startswith("__"):
            visit(value, 1)
    return out


@pytest.mark.parametrize(
    "path", source_seam.example_paths(), ids=[source_seam.example_name(p) for p in source_seam.example_paths()]
)
def test_every_engine_object_an_example_builds_reads_back(path, capsys):
    namespace = {"__name__": "__example__", "__file__": str(path)}
    exec(compile(source_seam.example_source(path, 0), str(path), "exec"), namespace)  # noqa: S102
    capsys.readouterr()
    for value in _held(namespace):
        try:
            back = _trip(value)
        except pickle.PicklingError as refused:
            # A source class the example defines in its own run is not one
            # pickle can import again; the refusal names it, as it should.
            assert "__example__" in str(refused), f"{path.name}: {refused}"
            continue
        assert _text_dates(value) == 0, f"{path.name}: {value!r} saves dates as text"
        if isinstance(value, hlx.MarketContext):
            assert back == value, f"{path.name}: {value!r}"
        elif isinstance(value, hlx.Instrument):
            assert _state(back) == _state(value), f"{path.name}: {value!r}"
        else:
            assert [(t.id, t.quantity, _state(t.instrument)) for t in back] == [
                (t.id, t.quantity, _state(t.instrument)) for t in value
            ], path.name
            assert back.market_context() == value.market_context(), path.name
