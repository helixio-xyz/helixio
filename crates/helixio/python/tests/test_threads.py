"""Pricing calls release the interpreter lock.

While one thread is inside a pricing call, another
Python thread keeps running, and a core error raised inside the released
section still surfaces as the mapped exception class.

**The claim is measured directly, not as a speedup and not as a rate.** Two
threads finishing in less than the serial sum is a property of the machine as
much as of the library: a GitHub runner's vCPUs can be SMT siblings of one
physical core, and two threads that genuinely run at once there can come out
*slower* than serial.

How fast a probe thread counts during the call, as a share of how fast it
counts while the main thread sleeps, is not a property of the lock alone
either. When a lock-holding call returns, the interpreter
hands the lock to the waiting probe for one switch interval before the
measurement can read the counter, so a held call still shows a burst of
counting; and on a loaded machine the probe's idle speed is starved, so that
burst is a large share of it. Measured on 14 cores with a 60 ms lock-holding
call: 0.04 to 0.05 idle, up to 0.14 beside 14 busy processes, up to 0.46
beside 28 and 0.63 beside 56 — enough for the control below, which must fail
the check, to pass a rate-based one.

What releasing the lock *means* is that the interpreter can run other Python
code during the call. So a probe thread notes the time on every turn of a
loop, and the test reads the probe's **longest stall** during one long
pricing call, as a share of the call's length. Held, the probe cannot take
one turn until the call returns, so the stall is the whole call and the share
is 1.0 on any machine under any load: nothing the scheduler does can let the
probe run. Released, the probe stalls only as long as the operating system
keeps it off a core: no time with a core to spare, one scheduling quantum at
a time on a single core. Load can only lengthen a stall, so the verdict
reads the best attempt: one attempt in which the probe ran through the call
shows the lock was released, and no attempt can show that of a held call.
"""

import datetime
import functools
import operator
import os
import threading
import time

import pytest

import helixio as hlx

from support import IDX, REFERENCE, on, risk_pair


#: How many times to measure; the verdict reads the best attempt. A held call
#: stalls the probe for its whole length every time, so more attempts only
#: give a released call more chances to be seen on a busy machine.
ATTEMPTS = 3

#: The longest stall the probe may show during a released call, as a share of
#: the call's length.
#:
#: Measured, 14-core machine, a 150 ms call: a C call holding the lock 1.00
#: every time, idle and beside 14, 28 and 56 busy processes alike. A released
#: call shows the scheduler's quantum, a few milliseconds to ten, against a
#: call of fifty or more. A half is clear of both ends.
CEILING = 0.5

#: The subject must be ONE call much longer than the interpreter's switch
#: interval (5 ms) and than a scheduling quantum (about 10 ms). Between two
#: short calls the main thread is back in Python, where the probe gets the
#: lock every switch interval anyway, so a string of 1 ms calls that each held
#: the lock would never stall the probe for long and would read as released.
LONG_CALL = 0.05


class _Probe:
    """A Python thread noting the time on every turn of its loop."""

    def __init__(self) -> None:
        self.last = time.perf_counter()
        self.worst = 0.0
        self._running = True
        self._thread = threading.Thread(target=self._loop, daemon=True)
        self._thread.start()

    def _loop(self) -> None:
        while self._running:
            now = time.perf_counter()
            if now - self.last > self.worst:
                self.worst = now - self.last
            self.last = now

    def stall_during(self, call) -> tuple[float, float]:
        """The probe's longest stall during `call`, and how long the call
        took, both in seconds.

        The stall still open when the call returns counts: after a call that
        held the lock the probe may not have run yet, so its one stall is the
        time since its last turn, and reading only closed stalls would miss it.

        The call and the clock that times its end run inside one C call, the
        `list` over the `map`. The interpreter offers the lock to a waiting
        thread whenever a call returns to the bytecode loop, so a clock read
        on the next line would be read after the probe had its turn, and on a
        loaded machine that turn can last as long as the call did. Read this
        way, the end of a C call that held the lock is its own end.
        """
        time.sleep(0.01)  # let the probe take a turn, so no stall is open
        self.worst = 0.0
        start = time.perf_counter()
        _, end = list(map(operator.call, (call, time.perf_counter)))
        return max(self.worst, end - max(self.last, start)), end - start

    def stop(self) -> None:
        self._running = False
        self._thread.join()


def _probe_stalls(call, reference, attempts: int = ATTEMPTS) -> tuple[float, float]:
    """The probe's longest stall during `call` as a share of the call's
    length, in its best attempt, and the same for `reference`, measured in
    the same attempts so load moves both.

    The length is the shortest the call was seen to take, and the stall of a
    held call is never shorter than the call itself, whichever attempt each
    is taken from.
    """
    probe = _Probe()
    try:
        pairs = [(call, []), (reference, [])]
        for _ in range(attempts):
            for fn, sink in pairs:
                sink.append(probe.stall_during(fn))
        shares = []
        for _, seen in pairs:
            stall = min(stall for stall, _ in seen)
            length = min(length for _, length in seen)
            shares.append(min(stall / length, 1.0))
        return shares[0], shares[1]
    finally:
        probe.stop()


def _lock_holding_call():
    """A C call that holds the interpreter lock from start to finish.

    `sum` over a `range` runs its loop in C and never returns to the
    bytecode loop where a thread could be asked to drop the lock, so nothing
    else runs until it returns. It is handed back as a `partial`, itself
    called in C, so no Python frame stands between the caller and the sum.
    Sized to last at least 150 ms here, by its fastest run of three, which is
    three times `LONG_CALL`. A timing on a loaded machine includes time spent
    off the core, and one taken on an efficiency core is slow beside the same
    work on a performance core, so a call sized to barely clear `LONG_CALL`
    can then run shorter than it: sized to 60 ms by one timing, it ran in 20
    to 48 ms beside 42 busy processes on 14 cores.
    """
    n = 1 << 16
    while True:
        fastest = float("inf")
        for _ in range(3):
            start = time.perf_counter()
            sum(range(n))
            fastest = min(fastest, time.perf_counter() - start)
        if fastest >= 3 * LONG_CALL:
            break
        n *= 2

    return functools.partial(sum, range(n))


#: Load per core above which the machine cannot answer the question.
#:
#: The probe needs a core to show that it could run; on a machine with none to
#: give, the scheduler stalls it during a released call too, and every attempt
#: can read as held. A test that fails at random is worse than one that says
#: why it cannot look: the first teaches a reader to ignore it.
BUSY = 0.7


def _skip_if_the_machine_cannot_answer() -> None:
    try:
        load = os.getloadavg()[0]
    except (OSError, AttributeError):  # pragma: no cover - not on this platform
        return
    cores = os.cpu_count() or 1
    if load >= cores * BUSY:
        pytest.skip(
            f"load {load:.1f} on {cores} cores leaves the probe no time to "
            "show it could run, so the claim cannot be measured here"
        )


def _assert_releases_the_lock(call, what: str, attempts: int = ATTEMPTS) -> None:
    _skip_if_the_machine_cannot_answer()
    start = time.perf_counter()
    call()
    length = time.perf_counter() - start
    assert length >= LONG_CALL, (
        f"{what} took {length * 1000:.1f} ms, too short to tell a released "
        "call from a string of held ones; make the subject longer"
    )
    stall, held = _probe_stalls(call, _lock_holding_call(), attempts)
    assert stall <= CEILING, (
        f"{what}: another thread stalled for {stall:.3f} of the call in its "
        f"best attempt (a lock-holding call, measured in the same attempt, "
        f"stalled it for {held:.3f}); at most {CEILING} means the call "
        "released the lock."
    )


def _callable_on_the_lattice(years: int):
    """A callable bond with a call every year, and its market: one valuation
    rolls back a Hull-White lattice over the whole life, which makes it a
    single long core call."""
    valuation = datetime.date(2026, 1, 1)
    bond = hlx.products.fixed_rate_bond(
        "USD", valuation, datetime.date(2026 + years, 1, 1), coupon=0.06, frequency="Annual", day_count="30/360"
    )
    callable_ = hlx.products.callable_bond(
        bond,
        [{"date": datetime.date(2027 + k, 6, 15), "price": 100.0, "kind": "call"} for k in range(years - 1)],
    )
    curve = hlx.curves.DiscountCurve(valuation, [(datetime.date(2028 + years, 1, 1), 0.3)])
    market = (
        hlx.MarketContext(valuation)
        .with_discount("USD", curve)
        .with_hull_white("USD", 0.03, 0.012)
    )
    return callable_, market


def _a_long_lattice_valuation():
    """A callable bond whose one valuation lasts at least three times
    `LONG_CALL` here, by its fastest run of three, and its market.

    The life is found, not fixed, for the reason `_lock_holding_call` gives:
    a 100-year bond that clears `LONG_CALL` on one machine runs in 41 ms on a
    faster one, and the check then refuses to look. The valuation's cost
    grows with the life, so the life doubles until the call is long enough.
    """
    years = 100
    while True:
        callable_, market = _callable_on_the_lattice(years)
        callable_.npv(market)  # warm: first-touch costs are not the claim
        fastest = float("inf")
        for _ in range(3):
            start = time.perf_counter()
            callable_.npv(market)
            fastest = min(fastest, time.perf_counter() - start)
        if fastest >= 3 * LONG_CALL or years >= 3200:
            return callable_, market
        years *= 2


def test_book_risk_releases_the_lock():
    callable_, market = _callable_on_the_lattice(15)
    book = hlx.Book().add("CALLABLE-15Y", callable_, 1.0)
    risk_pair(book, market)  # warm: first-touch costs are not the claim
    _assert_releases_the_lock(lambda: risk_pair(book, market), "Book.risk")



def test_a_core_error_still_surfaces_as_the_taxonomy(curve):
    # A market with no projection curve for the swap's index.
    bare = hlx.MarketContext(REFERENCE).with_discount("USD", curve)
    swap = hlx.products.vanilla_swap(
        "USD", REFERENCE, datetime.date(2031, 1, 1), fixed_rate=0.0320, index=IDX, notional=10_000_000.0, side="receiver"
    )
    book = hlx.Book().add("RATES-001", swap, 1.0)
    with pytest.raises(hlx.PricingError):
        on(book, bare).npv()
    with pytest.raises(hlx.HelixError):
        risk_pair(book, bare)


def test_instrument_npv_releases_the_lock():
    """`Instrument.npv` releases the lock as `Book.risk` does."""
    callable_, market = _a_long_lattice_valuation()
    _assert_releases_the_lock(lambda: callable_.npv(market), "Instrument.npv")


def test_the_check_refuses_a_call_that_holds_the_lock():
    """**The check discriminates**, rather than being assumed to.

    A call that holds the interpreter lock throughout is put through the
    *same* helper as the subjects, not a copy of it, and must fail it. If it
    passed, the check would be reading something other than the lock and
    every other assertion here would be worth nothing.
    """
    with pytest.raises(AssertionError) as caught:
        _assert_releases_the_lock(_lock_holding_call(), "a lock-holding call")
    message = str(caught.value)
    assert "lock-holding" in message
    # The message says the reference was measured beside the subject, so a
    # reader is not sent looking for load between two measurements.
    assert "same attempt" in message


# --- one book, read from several threads -------------------------------------
#
# These read results, not speed. A book whose market is attached and offline
# is only read by its reading verbs, so any number of threads may be inside
# them at once and each gets the result it would get alone.

_CLOSE = datetime.date(2026, 11, 20)
_QUOTES = {"1Y": 0.0372, "2Y": 0.0362, "3Y": 0.0361, "5Y": 0.0368, "10Y": 0.0389, "30Y": 0.0405}
_TENORS = ("1Y", "2Y", "3Y", "5Y", "7Y", "10Y", "15Y", "20Y", "30Y")


def _shared_book(trades: int) -> hlx.Book:
    """A USD OIS book on an offline market: nothing to attach, nothing to
    fetch, so every reading verb only reads it."""
    market = hlx.MarketContext(_CLOSE).with_recipe_quotes("USD", {"USD-SOFR-OIS": _QUOTES})
    sofr = hlx.templates.get("USD-SOFR-OIS")
    swaps = [
        sofr.swap(_CLOSE).with_maturity(tenor).with_notional(1e6 * (1 + k)).with_fixed_rate(0.03 + 0.001 * k).build()
        for k, tenor in enumerate(_TENORS)
    ]
    rows = [(f"T{i}", swaps[i % len(swaps)], 1.0 if i % 3 else -1.0) for i in range(trades)]
    return hlx.Book(rows, market=market)


def _together(*calls):
    """Runs `calls` at once, one thread each, released together; returns
    each one's result, or the exception it raised."""
    gate = threading.Barrier(len(calls))
    out = [None] * len(calls)

    def run(i, call):
        gate.wait()
        try:
            out[i] = call()
        except BaseException as raised:  # noqa: BLE001 - the test inspects it
            out[i] = raised

    threads = [threading.Thread(target=run, args=(i, call)) for i, call in enumerate(calls)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    return out


@pytest.mark.parametrize("trades", [200, 3_000])
def test_four_threads_report_one_book(trades):
    """Below and above one risk block: every call returns, none raises, and
    every result is the one a single thread gets."""
    book = _shared_book(trades)
    measures = [hlx.risk.NPV, hlx.risk.rates.DV01, hlx.risk.rates.PAR_LADDER]
    alone = book.report(measures).to_dict()

    def twenty():
        return [book.report(measures).to_dict() for _ in range(20)]

    for seen in _together(twenty, twenty, twenty, twenty):
        assert not isinstance(seen, BaseException), seen
        assert all(rows == alone for rows in seen)


def test_eight_threads_risk_one_book():
    book = _shared_book(3_000)
    frame = book.risk()
    alone = (frame.npv(), frame.risk().to_dict())

    def risk():
        frame = book.risk()
        return frame.npv(), frame.risk().to_dict()

    for seen in _together(*[risk] * 8):
        assert seen == alone


def test_mixed_readers_run_side_by_side():
    book = _shared_book(3_000)
    scenario = hlx.Scenario("+25bp").shift("rate_quotes(discount(USD))", 0.0025)
    alone = (
        book.npv(),
        book.report([hlx.risk.rates.DV01]).to_dict(),
        book.under(scenario).npv(),
        book.npv_by_trade().to_dict(),
    )
    for _ in range(10):
        seen = _together(
            book.npv,
            lambda: book.report([hlx.risk.rates.DV01]).to_dict(),
            lambda: book.under(scenario).npv(),
            lambda: book.npv_by_trade().to_dict(),
        )
        assert tuple(seen) == alone
    assert len(book) == 3_000, "a reading verb leaves the book as it was"


def test_a_changing_verb_is_refused_while_a_read_is_in_progress():
    """`add` changes the book in place, so it does not run beside a read: it
    raises and books nothing, and the read returns the book as it was."""
    book = _shared_book(40_000)
    extra = hlx.templates.get("USD-SOFR-OIS").swap(_CLOSE).with_maturity("5Y").with_fixed_rate(0.03).build()
    alone = book.report([hlx.risk.rates.DV01]).to_dict()
    refused = 0
    for _ in range(ATTEMPTS * 5):
        started = threading.Event()
        result = {}

        def read():
            started.set()
            result["rows"] = book.report([hlx.risk.rates.DV01]).to_dict()

        reader = threading.Thread(target=read)
        reader.start()
        started.wait()
        before = len(book)
        try:
            # Lands inside the report unless the report had already finished.
            time.sleep(0.002)
            book.add("LATE", extra, 1.0)
        except RuntimeError as raised:
            assert "in use by another thread" in str(raised) or "borrowed" in str(raised)
            refused += 1
            reader.join()
            assert len(book) == before, "a refused add books nothing"
            assert result["rows"] == alone
            break
        reader.join()
        # The add ran before or after the report: undo nothing, start again
        # on a fresh book so `alone` still describes it.
        book = _shared_book(40_000)
    assert refused == 1, "no add ever landed inside a report; make the book larger"
