"""Type stubs for the native module. Parity with the module is enforced by
``python/tests/test_stub_parity.py``, which walks classes, methods, and
functions in both directions."""

import datetime

_Locator = str | datetime.date | tuple[datetime.date, datetime.date] | tuple[str, str]
"""Where a quote sits on a sheet: a tenor, a contract code or a date as a string,
a date, or a window as a (start, end) pair of dates or contract codes."""
import types
from collections.abc import Callable, Iterable, Iterator, Mapping
from typing import Any, NamedTuple, overload

# New classes and functions go in a file of their own under `_stubs`.
from helixio._stubs import *

__version__: str

class HelixError(Exception):
    """Base for every failure originating in the helixrs core."""

class CurveError(HelixError):
    """A curve could not be built or could not answer a query."""

class PricingError(HelixError):
    """A valuation could not be produced from the market it was given."""

class RiskError(HelixError):
    """A risk pass failed in valuation or adjoint read-back."""

class CalibrationError(HelixError):
    """The solver could not fit or verify the calibration instruments."""

class MarketDataError(HelixError):
    """A market-data lookup asked for a value that was never supplied."""

class MissingMarketInputError(PricingError):
    """A valuation found no curve, vol surface, correlation, scalar, fixing or
    FX rate in the market.

    ``kind`` and ``key`` name the input as ``MarketContext.contents()`` lists it
    once supplied — ``("projection", "USD-SOFR")``, ``("swaption_vol", "EUR")``,
    ``("fixing", "EUR-EURIBOR-6M@2026-01-02")``; ``trade`` is the book trade the
    refusal came from, or ``None``."""

    kind: str
    key: str
    trade: str | None

class SolveError(PricingError):
    """A quote solve found no root in its bracket or did not converge."""

class ConvergenceError(CalibrationError):
    """A calibration or fit ran out of steps, sweeps or iterations."""

class NoLadderError(RiskError):
    """A par basis was asked of an input that no calibration instrument uses."""

class MissingFixingError(MarketDataError, MissingMarketInputError):
    """No fixing was published for the index on the date; ``kind`` and ``key``
    name it as ``MarketContext.contents()`` lists it. Also a
    ``MissingMarketInputError``, so one ``except`` catches every input a
    market does not hold."""

    kind: str
    key: str

class MissingFxRateError(MarketDataError, MissingMarketInputError):
    """No FX rate was supplied for the pair; ``kind`` and ``key`` name it as
    ``MarketContext.contents()`` lists it. Also a ``MissingMarketInputError``,
    so one ``except`` catches every input a market does not hold."""

    kind: str
    key: str

class SourceError(MarketDataError):
    """A market-data, recipe or calendar source itself failed — transport,
    authentication, a payload it could not read — as distinct from a key it
    does not hold, which is a gap."""

class SnapshotError(MarketDataError):
    """A snapshot built no market: ``gaps`` lists every strip, fixing, spot or
    curve the source did not supply, as ``family`` and ``key``."""

    gaps: Records

class Interpolation:
    """The scheme a discount curve reads between its pillars, as a value that
    carries its parameters.

    One member per parameter-free scheme — ``LogLinear``, ``BackwardFlat``,
    ``ForwardFlat``, ``LinearZero``, ``NaturalCubic``, ``NotAKnotCubic``,
    ``MonotoneConvex``, ``MonotoneCubic``, ``Akima``, ``Kruger``,
    ``MonotonicNaturalCubic``, ``KrugerZero`` — and
    ``tension_spline(sigma)`` / ``clamped_cubic(left, right)`` for the two that
    take them. Every ``interpolation`` parameter on a discount curve or a curve
    calibration takes the member or the code of a parameter-free scheme; a
    scheme that carries values is given as the value. ``code()`` is what
    ``str`` prints. Equal and hashable by value."""

    LogLinear: Interpolation
    BackwardFlat: Interpolation
    ForwardFlat: Interpolation
    LinearZero: Interpolation
    NaturalCubic: Interpolation
    NotAKnotCubic: Interpolation
    MonotoneConvex: Interpolation
    MonotoneCubic: Interpolation
    Akima: Interpolation
    Kruger: Interpolation
    MonotonicNaturalCubic: Interpolation
    KrugerZero: Interpolation

    def __init__(self, spelling: str) -> None: ...
    @staticmethod
    def members() -> list["Interpolation"]:
        """Every parameter-free scheme, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "Interpolation":
        """The scheme a spelling names — any code the core's parser takes —
        or `ValueError` listing the accepted spellings."""
    def __eq__(self, other: object) -> bool: ...
    def __hash__(self) -> int: ...
    @staticmethod
    def tension_spline(sigma: float) -> Interpolation:
        """A tension spline with tension `sigma`."""
    @staticmethod
    def anchored_linear_zero(anchor: float) -> Interpolation:
        """Linear in the zero rate, from the continuously compounded rate
        ``anchor`` at the reference date (on ACT/365 fixed time)."""
    @staticmethod
    def clamped_cubic(left: float, right: float) -> Interpolation:
        """A clamped cubic with the end slopes `left` and `right`."""
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The scheme's code, as `DiscountCurve.interpolation()` reads it back."""
    def read_log_df(self, taus: list[float], ys: list[float], tau: float) -> float:
        """The log discount factor this scheme reads at `tau` from knots at
        `taus` (year fractions, positive and strictly increasing) with log
        discount factors `ys`, the anchor `(0, 0)` implicit and the forward
        held flat past the last knot — what a `DiscountCurve` under this
        scheme reads. Malformed knots raise `ValueError` naming the defect."""

class CurveRecipe:
    """How a market would build the curves under one key, as topology: the
    discount segments in order, each a role and the template that builds it,
    and per projection index whether it telescopes onto the discount curve
    or has its own strip. It carries no tenor: the quote sheet is the grid.
    Read back from `MarketContext.recipe`; `str()` is the core's one-line
    summary."""

    def currency(self) -> str:
        """The currency the recipe builds for."""
    def overlap(self) -> Overlap:
        """What binding a sheet does where its segments overlap: `"trim"`
        (drop the later segment's quote and report it in
        `MarketContext.dropped_quotes()`), `"refuse"` or `"allow"`."""
    def discount_segments(self) -> Records:
        """The discount segments in declaration order: `role` (`deposit`,
        `policy`, `futures`, `swaps`, `fx_swaps`, `basis`, `fixed_float_xccy`,
        or `window`), `template`, and `window` (the dates of a window row,
        empty otherwise)."""
    def projection_indices(self) -> list[str]:
        """The projection indices the recipe resolves, in order."""
    def own_strip(self, index: str) -> str | None:
        """The template of `index`'s own strip, or `None` where it telescopes
        onto the discount curve or the recipe does not resolve it."""
    def telescopes(self, index: str) -> bool:
        """Whether `index` telescopes onto the discount curve rather than
        calibrating a forward curve of its own."""
    def windows(self) -> Records:
        """The windows the recipe fixes whatever the sheet says, as
        `(template, start, end)`."""
    def discount_via(self) -> str | None:
        """The hub currency this recipe's cross discount is derived through
        (`with_discount_via`), or `None`."""
    def is_fx_implied(self) -> bool:
        """Whether the discount curve is implied from FX swaps alone."""
    def __str__(self) -> str: ...

class DiscountCurve:
    """A discount curve, built from dated discount-factor pillars. A first
    pillar of exactly 1.0 on the reference date is the anchor the curve already
    holds, and is dropped; any other factor there
    is refused."""

    def __init__(
        self,
        reference: datetime.date | str,
        pillars: list[tuple[datetime.date | str, float]],
        interpolation: Interpolation | str = "loglinear",
        long_interpolation: Interpolation | str | None = None,
        changeover: datetime.date | str | None = None,
        rate_day_count: DayCountFraction | str = "ACT/365.FIXED",
    ) -> None: ...
    @staticmethod
    def flat(
        reference: datetime.date | str, rate: float, day_count: DayCountFraction | str = "ACT/365.FIXED"
    ) -> DiscountCurve:
        """One continuously compounded zero rate on ``day_count``, anchored at
        ``reference``: the discount factor to a date is ``exp(-rate × t)``."""
    @staticmethod
    def from_zero_rates(
        reference: datetime.date | str,
        nodes: list[tuple[datetime.date | str, float]],
        day_count: DayCountFraction | str = "ACT/365.FIXED",
    ) -> DiscountCurve:
        """Continuously compounded zero rates on ``day_count``, read linearly in
        the zero rate between nodes.
        Each node's discount factor is ``exp(-r × t)``. A node on ``reference``
        states the rate the first segment starts from; without one the first
        node's rate holds flat back to ``reference``. Past the last node the
        forward is held flat. The reading is linear in ACT/365 fixed time, the
        same line for every ACT/x day count, and exact at the nodes for any.
        Raises ``ValueError`` for a node before ``reference``, dates not strictly
        increasing, no node after ``reference``, or a non-finite rate."""
    def discount(self, at: datetime.date | str) -> float:
        """The discount factor to a date.

        Past the last pillar the curve carries on at its last segment's forward
        rate — a flat-forward extrapolation, taken silently rather than refused.
        A date before the reference date raises `ValueError`.
        """
    def zero_rate(self, at: datetime.date | str) -> float:
        """The continuously-compounded zero rate to `at`, under the curve's
        `rate_day_count` — ACT/365 fixed unless it was built with another.

        A property of the **curve**, on the measure it was told rates are
        quoted in. It is not the rate any index quotes: see `Index.forecast`,
        which is simple, on the index's own day count, over the index's own
        window.
        """
    def forward_rate(self, start: datetime.date | str, end: datetime.date | str) -> float:
        """The continuously-compounded forward rate between `start` and `end`, on
        ACT/365.

        As with `zero_rate`, a reading of the curve rather than of an index. A
        caller who wants the rate a coupon fixes on wants `Index.forecast`; for an
        ACT/360 index the two differ.
        """
    def parameter_count(self) -> int:
        """How many free parameters the curve has."""
    def natural(self) -> list[float]:
        """The fitted form's natural parameters, as Rust's `natural()` reads
        them: `[β0, β1, β2, λ]` for a Nelson-Siegel curve, `[β0, β1, β2, β3,
        λ1, λ2]` for a Svensson one, the decays squashed back to their natural
        scale. What `curves.fit_bond_curve` solved, read back without
        re-deriving it from the zero rates.

        Raises `ValueError` on any other curve: a piecewise curve has pillars,
        an exponential-splines fit has basis weights, and neither is a natural
        parameter vector.
        """
    def with_zero_spread(self, spread: float, day_count: DayCountFraction | str) -> DiscountCurve:
        """This curve under a flat continuously compounded zero spread on
        `day_count`, measured from its reference: each discount factor times
        `exp(−spread · τ)`."""
    def with_ultimate_forward(self, cutoff: datetime.date | str, last_liquid: float, ultimate: float, alpha: float) -> DiscountCurve:
        """Supply continuous forwards at cutoff and infinity and a nonnegative speed per ACT/365F year."""
    def rebased(self, reference: datetime.date | str) -> DiscountCurve:
        """This curve read forward from `reference`: its discount factor over
        its own there. A date before this
        curve's own reference is refused."""
    def with_spread(self, spread: DiscountCurve) -> DiscountCurve:
        """This curve's discount factors times `spread`'s, which must share its
        reference date. A zero-rate curve as `spread` adds its zero rates, on
        that curve's day count, to this curve's."""
    @staticmethod
    def fx_implied(
        base: DiscountCurve,
        pair: str,
        spot: float,
        spot_date: datetime.date | str,
        forwards: list[tuple[datetime.date | str, float]],
    ) -> DiscountCurve:
        """A curve implied by FX forwards over `base` by covered interest parity:
        for `pair` quoted as quote units per one base, the quote currency's
        discount factor is `(spot / F(t)) · DF_base(t) / DF_base(spot_date)`.
        The spot is the curve's one risk parameter; the outrights pin its shape."""
    @staticmethod
    def step_forward(
        reference: datetime.date | str,
        knots: list[tuple[datetime.date | str, str]],
        discount_factors: list[float],
    ) -> DiscountCurve:
        """A step curve: log-linear between pillars that carry an identity — a
        central-bank meeting, a turn of period, or none — so risk read back from
        it is keyed by the event. `knots` are `(date, tag)` pairs, the tag
        `"meeting:FED"` (any bank code), `"turn"` or `"anon"`; one discount
        factor per knot. `dates.meeting_dates` and `dates.turn_dates` give the
        dates."""
    def knot_tags(self) -> list[str] | None:
        """The tag of each pillar of a step curve, in date order, or `None` for a
        curve whose pillars carry no identity."""
    def nodes(self) -> Records:
        """The curve's pillars as one table: `date`, `discount_factor` and
        `zero_rate` (continuously compounded under `rate_day_count`), one row
        per pillar in date order, plus `tag` for a step curve. Each row's
        `discount_factor` is `discount(date)` and its `zero_rate` is
        `zero_rate(date)`. A curve with no pillars — flat, FX-implied, a fitted
        form or a spread over another curve — raises `ValueError` naming its
        kind rather than returning an empty table."""
    def interpolation(self) -> Interpolation:
        """The scheme the curve reads between its pillars, by its spelling."""
    def long_interpolation(self) -> tuple[Interpolation, datetime.date] | None:
        """The second scheme and the pillar it takes over at, when this curve
        reads under two.
        """
    def rate_day_count(self) -> DayCountFraction:
        """The day count this curve forms a **rate** under.

        Not what it discounts on. The pillars are dated discount factors, so
        the curve is a function of dates and this moves no factor it returns —
        it is read where `zero_rate` and `forward_rate` divide a log factor
        into a rate, and nowhere else.
        """

class SpreadCurve:
    """A continuously compounded spread over a date, applied on top of the
    discounting a security is priced on. Dated, its pillars are free parameters
    and report risk on the `security_spread` axis; flat, it is declared data
    and reports none."""

    def __init__(self, reference: datetime.date | str, pillars: list[tuple[datetime.date | str, float]]) -> None: ...
    @staticmethod
    def flat(reference: datetime.date | str, spread: float) -> SpreadCurve:
        """One constant spread, anchored at `reference`."""
    def reference_date(self) -> datetime.date:
        """The date the spread is measured from."""
    def spread(self, at: datetime.date | str) -> float:
        """Linear between pillars, flat beyond the last and before the first."""
    def pillars(self) -> list[tuple[datetime.date, float]]:
        """The dated pillars as `(date, spread)`; a flat spread has none."""
    def discount(self, at: datetime.date | str) -> float:
        """The factor the spread alone contributes: `exp(-s * tau)`."""

class RepoSpreadCurve:
    """A repo spread: the simple spreads a desk marks — GC against the
    overnight curve, a special against GC — at dated pillars, linear between
    them and flat outside, accruing on a money-market `day_count`. Pinned with
    `MarketContext.with_repo_spread` over a base, it adds in simple-rate space,
    `1/P = 1/P_base + s * tau`, and its pillars report risk on the repo axis."""

    def __init__(
        self,
        reference: datetime.date | str,
        pillars: list[tuple[datetime.date | str, float]],
        day_count: DayCountFraction | str = "ACT/360",
    ) -> None: ...
    @staticmethod
    def from_term_rates(
        base: DiscountCurve,
        quotes: list[tuple[datetime.date | str, float]],
        day_count: DayCountFraction | str = "ACT/360",
    ) -> RepoSpreadCurve:
        """The spread over `base` that reprices term repos quoted from its
        reference date, `quotes` as `(maturity, simple rate)` on `day_count`:
        each pillar is the rate less the base's simple rate to that date, so
        `1/P_repo = 1 + rate * tau` at every quote. A special over GC is the
        same call over the GC curve, or the two rates' difference."""
    def reference_date(self) -> datetime.date:
        """The date the spread is measured from."""
    def pillars(self) -> list[tuple[datetime.date, float]]:
        """The pillars as `(date, spread)`."""
    def day_count(self) -> DayCountFraction:
        """The money-market day count the spread accrues on."""
    def spread(self, at: datetime.date | str) -> float:
        """The spread at `at`: linear between pillars, flat outside."""

class SurvivalCurve:
    """A survival curve: the probability of surviving to a date."""

    def __init__(
        self,
        reference: datetime.date | str,
        pillars: list[tuple[datetime.date | str, float]],
        day_count: DayCountFraction | str = "ACT/365.FIXED",
    ) -> None: ...
    @staticmethod
    def default_density(
        reference: datetime.date | str,
        nodes: list[tuple[datetime.date | str, float]],
        day_count: DayCountFraction | str = "ACT/365.FIXED",
    ) -> SurvivalCurve:
        """A curve stated by its default density, linear between nodes, the
        first on `reference`."""
    @staticmethod
    def flat_hazard(
        reference: datetime.date | str, hazard: float, day_count: DayCountFraction | str = "ACT/365.FIXED"
    ) -> SurvivalCurve:
        """A curve with one constant hazard rate."""
    def survival(self, at: datetime.date | str) -> float:
        """The probability of surviving to a date."""
    def hazard_rate(self, at: datetime.date | str) -> float:
        """The instantaneous hazard rate `−d/dt ln S` at a date."""
    def density_at(self, at: datetime.date | str) -> float:
        """The default density `h·S` at a date;
        `default_density` is the constructor from densities."""

class Index:
    """An interest-rate, price or FX index: its conventions and the rate it quotes.

    Resolved from a registry code or display name, or built from conventions for
    a market the registry does not carry. Building one registers nothing.

    An accessor a kind does not carry raises ``ValueError`` naming the kind: a
    price index has no tenor, and saying so beats returning ``None``.
    """

    def __init__(self, spelling: str) -> None: ...
    @staticmethod
    def codes() -> list[tuple[IndexKind, str, str]]:
        """Every registered index, as `(kind, name, code)`.

        The set a rejection names, obtainable rather than only readable inside an
        error message.

        `name` is the index's **display name** — what `Index.name()` returns and
        what its fixings are stored under, so it is a name a caller can match on.
        """
    @staticmethod
    def ibor(
        name: str,
        currency: str,
        tenor: Period | str,
        day_count: DayCountFraction | str,
        fixing_calendar: Calendar,
        fixing_lag_days: int,
        business_day_convention: BusinessDayConvention | str | None = None,
        end_of_month: bool = True,
    ) -> Index:
        """Builds a term (IBOR-style) index from its conventions.

        **Registers nothing.** The result is a value to pass explicitly; what any
        other index resolves to is unchanged, and no other caller can observe
        that this was built.
        """
    @staticmethod
    def inflation(
        name: str,
        region: str,
        currency: str,
        publication_frequency: Frequency | str,
        observation_lag_months: int,
        index_interpolation: IndexInterpolation | str,
    ) -> Index:
        """Builds a price (inflation) index from its conventions. Registers nothing,
        on the same terms as `Index.ibor` and `Index.overnight`.

        Spelled `inflation`, not `price`: the surface already calls this store
        by that word — `with_inflation_curve`, `inflation_curve`, and the
        `("inflation", "US-CPI-U")` a linked product declares — so a caller who
        has seen any of those will guess it.

        `publication_frequency` and `index_interpolation` take exactly the spellings
        `Index.publication_frequency()` and `Index.interpolation()` print — that
        identity is what makes the round trip one rather than a conversion. The
        observation lag is whole months, as the struct holds it and
        `Index.observation_lag_months()` reports it.
        """
    @staticmethod
    def overnight(
        name: str,
        currency: str,
        day_count: DayCountFraction | str,
        fixing_calendar: Calendar,
        publication_lag_days: int = 0,
        business_day_convention: BusinessDayConvention | str | None = None,
        end_of_month: bool = False,
    ) -> Index:
        """Builds an overnight (RFR) index from its conventions. Registers nothing,
        on the same terms as `Index.ibor`.
        """
    @staticmethod
    def fx(
        base: str,
        quote: str,
        fixing_calendar: Calendar,
        fixing_lag_days: int,
        settlement: Calendar | None = None,
    ) -> Index:
        """An FX index for `base`/`quote` — fixings quote per one base — fixing on
        `fixing_calendar` with the stated lag to the value date, which is also a
        business day of `settlement` when given (the USD spot rule,
        ``settlement=Calendar("USNY")``). Its name, `FX-BASEQUOTE`, keys its
        fixings and names a non-deliverable forward's settlement."""
    def pair(self) -> str:
        """The pair an FX index names, as `BASEQUOTE`."""
    def value_date(self, fixing_date: datetime.date | str) -> datetime.date:
        """The value date an FX fixing settles on. FX indices only."""
    def kind(self) -> IndexKind:
        """Which kind of index this is: `"Overnight"`, `"Ibor"`, `"Fx"` or `"Price"`."""
    def name(self) -> str:
        """The index's display name — the key its fixings are stored under."""
    def code(self) -> str:
        """The registry code this index resolved under.

        A constructed index has none, and says so rather than inventing one.
        """
    def currency(self) -> str:
        """The ISO 4217 currency the index quotes in."""
    def tenor(self) -> Period:
        """The index's tenor, as a tenor string (`"3M"`). Term indices only."""
    def day_count(self) -> DayCountFraction:
        """The index's accrual day count."""
    def fixing_calendar(self) -> Calendar:
        """The calendar the index's fixings are published on.

        The same calendar object the engine resolves, so a caller stepping dates
        on it steps them the way the index's own arithmetic does.
        """
    def fixing_lag_days(self) -> int:
        """The fixing lag, in good business days."""
    def business_day_convention(self) -> BusinessDayConvention:
        """The index's conventional business-day convention."""
    def end_of_month(self) -> bool:
        """The index's conventional end-of-month rule."""
    def region(self) -> str:
        """The region a price index covers."""
    def publication_frequency(self) -> Frequency:
        """How often a price index publishes, as a frequency code (`1M` for a
        monthly CPI). Refused for a rate index, which fixes daily.
        """
    def observation_lag_months(self) -> int:
        """A price index's availability lag, in whole months."""
    def reference_month(self, date: datetime.date | str) -> datetime.date:
        """The first day of the lagged reference month for `date`.

        The date `calibration.inflation` names for a calibration instrument's pillar. Price
        indices only."""

    def interpolation(self) -> IndexInterpolation:
        """How a price index maps a coupon date onto its monthly prints."""
    def fixing_date(self, accrual_start: datetime.date | str) -> datetime.date:
        """The fixing date for an accrual starting on the date; for an FX index
        the date is the value date and the answer is its spot fixing date."""
    def maturity_date(self, value_date: datetime.date | str) -> datetime.date:
        """The end of the window a rate valued on `value_date` covers: the value
        date advanced by the index's **tenor** under its own conventions.

        Not the coupon's accrual end: a schedule's business-day convention may
        have moved a boundary, and the index still quotes its tenor.
        """
    def forecast(self, curve: DiscountCurve, value_date: datetime.date | str) -> float:
        """The rate this index quotes for a period **starting** on `value_date`,
        projected off `curve`.

        The simple forward over the index's own window, on the index's own day
        count — the same expression the engine applies to an unfixed coupon, so
        this reproduces the rate a priced instrument reports.

        **Not `DiscountCurve.forward_rate`**, which is continuously compounded on
        ACT/365 and is a property of the curve rather than of any index. For an
        ACT/360 index the two differ.

        A price or FX index refuses: each forecasts through a different seam.
        """

class LevelInterpolation:
    """How an inflation curve reads an index level between its nodes:
    ``Linear`` in the level, or ``LogLinear``. ``InflationCurve`` and
    ``calibration.inflation`` take the member or its string."""

    Linear: LevelInterpolation
    LogLinear: LevelInterpolation

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["LevelInterpolation"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "LevelInterpolation":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class InflationCurve:
    """An inflation index-level curve."""

    def __init__(
        self,
        reference: datetime.date | str,
        nodes: list[tuple[datetime.date | str, float]],
        level_interpolation: LevelInterpolation | str = "linear",
        day_count: DayCountFraction | str = "ACT/365.FIXED",
        seasonality: list[float] | None = None,
        seasonality_base_month: int = 1,
    ) -> None:
        """Twelve monthly `seasonality` factors reshape the level against the
        first node's month, so the anchor reads back unchanged and only the
        factors' relative shape matters. The first factor is
        `seasonality_base_month`'s (1–12, January by default) and the rest run
        on in calendar order."""

    def index_level(self, at: datetime.date | str) -> float:
        """The index level at a date."""

class BaseCorrelation:
    """A base-correlation skew across an index's capital structure."""

    def __init__(self, points: list[tuple[float, float]]) -> None: ...
    @staticmethod
    def flat(rho: float) -> BaseCorrelation:
        """One correlation for every detachment."""
    def correlation(self, detachment: float) -> float:
        """The base correlation at a detachment point."""

class CmsSpreadCorrelationCurve:
    """The market's correlation between two swap indices' rates by option
    expiry in years — linear between pillars, flat beyond them — or one flat
    mark with no pillar, or a 2-D surface by expiry and strike."""

    def __init__(self, pillars: list[tuple[float, float]]) -> None: ...
    @staticmethod
    def flat(correlation: float) -> CmsSpreadCorrelationCurve:
        """One correlation at every expiry, with no pillar."""
    @staticmethod
    def with_strikes(nodes: list[tuple[tuple[float, float], float]]) -> CmsSpreadCorrelationCurve:
        """A 2-D surface from ((expiry, strike), correlation) nodes."""
    def is_flat(self) -> bool:
        """Whether this is the flat mark, with no pillar."""
    def is_surface(self) -> bool:
        """Whether this is a 2-D surface."""
    def expiries(self) -> list[float]:
        """The pillar expiries in years; empty for a flat mark."""
    def parameters(self) -> list[float]:
        """The correlations, one per pillar (or the one flat mark)."""
    def correlation(self, expiry_years: float, strike: float | None = None) -> float:
        """The correlation at an option expiry in years and strike (if a surface)."""

class CreditVolSurface:
    """The Black volatility of a credit name's forward CDS spread by option
    expiry, in years: linear in total variance between quoted expiries, flat
    beyond them."""

    def __init__(self, points: list[tuple[float, float]]) -> None: ...
    @staticmethod
    def flat(vol: float) -> CreditVolSurface:
        """One vol at every expiry."""
    def points(self) -> list[tuple[float, float]]:
        """The quoted `(expiry_years, vol)` points, in order."""
    def vol(self, expiry_years: float) -> float:
        """The vol at `expiry_years`."""

class StripScheme:
    """How caplet vols are stripped from cap quotes: ``ConstantBetweenQuotes`` or
    one vol ``PerCaplet``. The strippers' ``scheme`` takes the member or its
    string."""

    ConstantBetweenQuotes: StripScheme
    PerCaplet: StripScheme

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["StripScheme"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "StripScheme":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class DeltaConvention:
    """How an FX delta is quoted: ``Spot`` or ``Fwd``, each plain or
    premium-adjusted (``PaSpot``, ``PaFwd``). Every ``delta_convention``
    parameter takes the member or its string (``"spot"``, ``"forward_premium"``).
    A member is not its string."""

    Spot: DeltaConvention
    Fwd: DeltaConvention
    PaSpot: DeltaConvention
    PaFwd: DeltaConvention

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["DeltaConvention"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "DeltaConvention":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class VolConvention:
    """How a rate volatility is quoted: ``Normal`` (basis-point) or
    ``Lognormal``. Every ``vol_convention`` parameter takes the member or its
    string."""

    Normal: VolConvention
    Lognormal: VolConvention

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["VolConvention"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "VolConvention":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class StrikeAxis:
    """What a cube's strikes measure: an ``Absolute`` rate, or a
    ``SpreadToAtm`` over the forward. Every ``strike_axis`` parameter takes the
    member or its string."""

    Absolute: StrikeAxis
    SpreadToAtm: StrikeAxis

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["StrikeAxis"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "StrikeAxis":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class FxVolSmile:
    """One expiry's smile: `(quote, vol)` nodes, the quote spelled as the market
    spells it — ``"25P"``, ``"ATM"``, ``"25C"`` — held from the lowest strike's
    quote to the highest's."""

    def __init__(self, nodes: list[tuple[str, float]]) -> None: ...
    @staticmethod
    def from_quotes(atm: float, risk_reversal: float, butterfly: float) -> FxVolSmile:
        """The ATM vol and the 25-delta wings from a risk reversal and a butterfly."""
    def quotes(self) -> list[str]:
        """The node quotes, in smile order: puts, ATM, calls."""
    def vols(self) -> list[float]:
        """The node vols, in smile order."""

class FxVolSurface:
    """An FX volatility surface: one smile per expiry."""

    def __init__(
        self,
        base: str,
        quote: str,
        reference: datetime.date | str,
        smiles: list[
            tuple[datetime.date | str, float, float, float] | tuple[datetime.date | str, FxVolSmile]
        ],
        delta_convention: DeltaConvention | str = "spot",
        day_count: DayCountFraction | str = "ACT/365.FIXED",
    ) -> None: ...
    def expiries(self) -> list[datetime.date]:
        """The expiries the surface has smiles at."""
    def day_count(self) -> DayCountFraction:
        """The measure the surface's total variance is counted in."""

    def smile(self, expiry: datetime.date | str) -> FxVolSmile | None:
        """The smile stored at exactly `expiry`, not an interpolation."""
    def quotes(self) -> list[str]:
        """The quotes every smile carries, in smile order: puts, ATM, calls."""
    def vol_at_quote(self, expiry: datetime.date | str, quote: str) -> float:
        """The vol the surface holds for `quote` at `expiry`: the node itself at
        a stored expiry, or its blend in total variance between the stored
        expiries either side, flat beyond the ends. A node read, before any
        strike is resolved.
        """
    def vol_at_strike(self, expiry: datetime.date | str, strike: float, forward: float, df_base: float) -> float:
        """The vol at `strike` for an option expiring at `expiry`, given the
        pair's `forward` to delivery and the base currency's discount factor
        `df_base`: each node placed at the strike its quote resolves to, then
        linear in log-moneyness between the adjacent node strikes and flat
        beyond the wings; across expiries linear in total variance.
        """
    def strike_at_delta(self, expiry: datetime.date | str, delta: float, forward: float, df_base: float) -> float:
        """The strike at which an option expiring at `expiry` has `delta` under
        the smile's own vol at that strike — the strike-vol fixed point a
        delta-labelled trade resolves to — given the pair's `forward` and the
        base currency's discount factor `df_base`, in the surface's delta
        convention. A positive delta is a call's, a negative one a put's.
        `vols.strike_from_delta` is the same read at one fixed vol."""

class RateVolSurface:
    """A rate volatility surface on an expiry x tenor grid, optionally smiled."""

    def __init__(
        self,
        expiries: list[float],
        tenors: list[float],
        vols: list[list[float]],
        vol_convention: VolConvention | str = "normal",
        day_count: DayCountFraction | str = "ACT/365.FIXED",
    ) -> None:
        """`day_count` is the basis the expiry axis is measured on: every reader
        counts the years from valuation to a fixing or expiry on it, both to
        read the vol and as the variance time."""
    def with_linear_volatility(self, enabled: bool) -> RateVolSurface:
        """Return a grid interpolating volatility across expiries if enabled, total variance otherwise."""
    def linear_volatility(self) -> bool:
        """Whether interpolation across expiries is linear in volatility."""
    def day_count(self) -> DayCountFraction:
        """The day count the expiry axis is measured on."""
    @staticmethod
    def smile(
        expiries: list[float],
        tenor_years: float,
        strikes: list[float],
        vols: list[list[float]],
        vol_convention: VolConvention | str = "normal",
        strike_axis: StrikeAxis | str = "absolute",
    ) -> RateVolSurface:
        """A surface carrying a smile: one tenor, ascending strikes, read on
        the named strike axis."""

    @staticmethod
    def cube(
        expiries: list[float],
        tenors: list[float],
        strikes: list[float],
        vols: list[list[list[float]]],
        vol_convention: VolConvention | str = "normal",
        strike_axis: StrikeAxis | str = "absolute",
    ) -> RateVolSurface:
        """A surface over all three axes: `vols[expiry][tenor][strike]`, whose
        strikes are absolute rates or spreads to the at-the-money forward as
        `strike_axis` names."""

    def expiries(self) -> list[float]:
        """The expiries the grid is quoted on, in years."""
    def tenors(self) -> list[float]:
        """The tenors the grid is quoted on, in years."""
    def strike_axis(self) -> StrikeAxis:
        """What the strike pillars measure: `absolute` or `spread_to_atm`."""

    def strikes(self) -> list[float] | None:
        """The strikes the smile is quoted on, where the surface carries one."""
    def vol(
        self, expiry_years: float, tenor_years: float, strike: float | None = None
    ) -> float:
        """The vol at `(expiry_years, tenor_years)`, both year fractions —
        linear in vol across the tenor axis, by default linear in total variance across
        the expiry axis, flat beyond every edge — and at `strike` where the
        surface carries a smile, linear in vol between strikes and flat
        beyond. A surface quoted at the money answers every strike alike; a
        smiled one must be given a strike.
        """
    def vol_convention(self) -> VolConvention:
        """Whether the vols are normal or lognormal.

        Spelled the same as the constructor's keyword, so a value read out of
        one surface passes straight back into another without being renamed in
        the caller's hands.
        """

class YoyVolSurface:
    """A year-on-year inflation optionlet vol surface over expiry x absolute
    YoY strike, pinned per price index: normal or lognormal, a lognormal one
    optionally displaced (a displacement of one prices on `1 + rate`). Each
    optionlet reads it at the time from the first of the month of
    (valuation - lag) to its period end - lag, ACT/365F."""

    def __init__(
        self,
        expiries: list[float],
        strikes: list[float],
        vols: list[list[float]],
        vol_convention: VolConvention | str = "normal",
        displacement: float = 0.0,
    ) -> None: ...
    @staticmethod
    def flat(
        vol: float,
        vol_convention: VolConvention | str = "normal",
        displacement: float = 0.0,
    ) -> YoyVolSurface:
        """One vol at every expiry and strike."""
    def expiries(self) -> list[float]:
        """The expiries the grid is quoted on, in years."""
    def strikes(self) -> list[float] | None:
        """The strikes the smile is quoted on; `None` on a flat surface."""
    def vol_convention(self) -> VolConvention:
        """Whether the vols are normal or lognormal."""
    def displacement(self) -> float:
        """The lognormal displacement; zero on a normal or plain Black surface."""
    def vol(self, expiry_years: float, strike: float) -> float:
        """The vol at `expiry_years` and the absolute YoY `strike`."""
    def __repr__(self) -> str: ...


class CpiVolSurface:
    """A zero-coupon CPI option vol surface over expiry x annualised
    zero-coupon strike, pinned per price index: lognormal is Black on the
    forward index ratio I(T)/I(T0) at strike (1+k)^tau, normal is Bachelier on
    that ratio (the vol in ratio units). Read at the time from the first of
    the month of (valuation - lag) to maturity - lag, ACT/365F."""

    def __init__(
        self,
        expiries: list[float],
        strikes: list[float],
        vols: list[list[float]],
        vol_convention: VolConvention | str = "lognormal",
    ) -> None: ...
    @staticmethod
    def flat(vol: float, vol_convention: VolConvention | str = "lognormal") -> CpiVolSurface:
        """One vol at every expiry and strike."""
    def expiries(self) -> list[float]:
        """The expiries the grid is quoted on, in years."""
    def strikes(self) -> list[float] | None:
        """The annualised strikes the smile is quoted on; `None` on a flat surface."""
    def vol_convention(self) -> VolConvention:
        """Whether the vols are normal or lognormal."""
    def vol(self, expiry_years: float, strike: float) -> float:
        """The vol at `expiry_years` and the annualised `strike`."""
    def __repr__(self) -> str: ...

class SabrFormula:
    """The expansion a SABR smile is read under: Hagan's lognormal
    (``HaganLognormal``), Hagan's normal (``HaganNormal``), or the normal
    beta = 0 form that reads a negative forward (``NormalBetaZero``). Every
    ``formula`` parameter takes the member or its string."""

    HaganLognormal: SabrFormula
    HaganNormal: SabrFormula
    NormalBetaZero: SabrFormula

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["SabrFormula"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "SabrFormula":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class SabrVolSurface:
    """A SABR rate smile over expiry x tenor: ATM vol, rho and nu at each node,
    beta and the shift stated once, alpha by default implied at each read from the ATM
    vol at the read's own forward. Pinned with ``with_swaption_vols`` or
    ``with_cap_vols`` beside a grid."""

    def __init__(
        self,
        expiries: list[float],
        tenors: list[float],
        formula: SabrFormula | str,
        beta: float,
        shift: float,
        atm_vols: list[list[float]],
        rhos: list[list[float]],
        nus: list[list[float]],
    ) -> None: ...
    def with_alpha_interpolation(self, forwards: list[list[float]]) -> SabrVolSurface:
        """Return a surface interpolating alpha at fixed expiry-by-tenor reference forwards."""
    def interpolates_alpha(self) -> bool:
        """Whether reads interpolate alpha at fixed node forwards."""
    def expiries(self) -> list[float]:
        """The expiry pillars, in years."""
    def tenors(self) -> list[float]:
        """The tenor pillars, in years."""
    def formula(self) -> SabrFormula:
        """The formula's spelling."""
    def beta(self) -> float:
        """The CEV exponent."""
    def shift(self) -> float:
        """The displacement."""
    def vol_convention(self) -> VolConvention:
        """The convention the formula's vols are quoted in."""
    def node_parameters(self, expiry_years: float, tenor_years: float) -> tuple[float, float, float]:
        """``(atm_vol, rho, nu)`` at a point: bilinear between nodes, flat beyond."""
    def vol(self, expiry_years: float, tenor_years: float, forward: float, strike: float) -> float:
        """The smile's vol for `strike` at `forward`, in the formula's convention."""
    def is_fitted(self) -> bool:
        """Whether the surface was fitted, carrying the quote Jacobian a par vega reads."""
    def __repr__(self) -> str: ...

class SabrSpec:
    """How a grid is fitted to SABR: the formula, beta and the shift, all
    stated, and the acceptance — the RMS vol error as a fraction of a slice's
    mean quote — with the Halton restarts a slice may spend reaching it."""

    def __init__(
        self,
        formula: SabrFormula | str,
        beta: float,
        shift: float,
        *,
        accept: float = 2e-3,
        max_restarts: int = 20,
        vega_weighted: bool = True,
        interpolate_alpha: bool = False,
    ) -> None: ...
    @property
    def formula(self) -> SabrFormula:
        """The formula's spelling."""
    @property
    def beta(self) -> float:
        """The CEV exponent."""
    @property
    def shift(self) -> float:
        """The displacement."""
    @property
    def accept(self) -> float:
        """The acceptance, as a fraction of a slice's mean quote."""
    @property
    def vega_weighted(self) -> bool:
        """Use normalized vega weights when true and equal weights otherwise."""
    @property
    def interpolate_alpha(self) -> bool:
        """Interpolate alpha using fixed calibration forwards when enabled."""
    @property
    def max_restarts(self) -> int:
        """The Halton restarts a slice may spend."""
    def __repr__(self) -> str: ...

class SabrFit:
    """A fitted SABR surface and the diagnostics of each slice that built it."""

    @property
    def surface(self) -> SabrVolSurface:
        """The fitted surface, carrying its quote Jacobian."""
    def diagnostics(self) -> Records:
        """One row per slice: node, forward, parameters, errors, restarts, and
        whether it was accepted and passed the butterfly check."""
    def __repr__(self) -> str: ...

class FutureOptionVolSurface:
    """A listed bond future's option vol surface over listed expiry dates x
    strikes per 100 face, pinned per contract: lognormal is a Black-76 price
    vol, normal a Bachelier price vol in points per year. Sticky-strike: linear
    in vol between strikes, linear in total variance between expiries, flat
    beyond every edge; time is `day_count` (ACT/365F unless stated) from
    `reference`."""

    def __init__(
        self,
        reference: datetime.date | str,
        expiries: list[datetime.date | str],
        strikes: list[float],
        vols: list[list[float]],
        vol_convention: VolConvention | str = "lognormal",
        day_count: DayCountFraction | str = "ACT/365.FIXED",
    ) -> None: ...
    @staticmethod
    def flat(
        reference: datetime.date | str,
        vol: float,
        vol_convention: VolConvention | str = "lognormal",
        day_count: DayCountFraction | str = "ACT/365.FIXED",
    ) -> FutureOptionVolSurface:
        """One vol at every expiry and strike, marked on `reference`."""
    def day_count(self) -> DayCountFraction:
        """The day count the vols are quoted per year of."""
    def reference(self) -> datetime.date:
        """The date the surface was marked on."""
    def expiries(self) -> list[datetime.date]:
        """The listed expiries; empty on a flat surface."""
    def strikes(self) -> list[float]:
        """The strikes, per 100; empty on a flat surface."""
    def vol_convention(self) -> VolConvention:
        """Whether the vols are normal or lognormal."""
    def vol(self, expiry: datetime.date | str, strike: float) -> float:
        """The vol at `expiry` and `strike`."""
    def __repr__(self) -> str: ...

class CouponDiscounting:
    """Curve used to discount interim coupons on a bond forward."""

    Repo: CouponDiscounting
    Csa: CouponDiscounting

    def __str__(self) -> str: ...
    def code(self) -> str:
        """Return the canonical spelling, ``"repo"`` or ``"csa"``."""
    @staticmethod
    def members() -> list["CouponDiscounting"]:
        """All supported coupon discounting modes."""
    @staticmethod
    def parse(spelling: str) -> "CouponDiscounting":
        """Return the member for the spelling or raise ValueError."""

class PriceBasis:
    """Whether a bond price includes accrued interest.

    ``Clean`` or ``Dirty``; every bond reading that takes a ``basis`` takes the
    member or its string. A member is not equal to its string; ``code()`` is
    the string the parser takes."""

    Clean: PriceBasis
    Dirty: PriceBasis

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["PriceBasis"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "PriceBasis":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class CallKind:
    """Whose option a callability is: the issuer's ``Call`` or the holder's
    ``Put``. A ``callable_bond`` schedule row carries the member or its string."""

    Call: CallKind
    Put: CallKind

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["CallKind"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "CallKind":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class DayType:
    """The days a lag counts: ``Business`` days on a calendar, or ``Calendar``
    days. ``Calendar.settle`` and ``FixedRateBond.with_ex_div`` take the member
    or the string."""

    Business: DayType
    Calendar: DayType

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["DayType"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "DayType":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class AccrualOnDefault:
    """How premium accrued since the last coupon settles on default:
    ``Proportional`` (the ISDA standard model's), ``Halfway``, or ``NoAccrual``
    (code ``none``).
    ``credit_default_swap`` takes the member or its string."""

    Proportional: AccrualOnDefault
    Halfway: AccrualOnDefault
    NoAccrual: AccrualOnDefault

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["AccrualOnDefault"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "AccrualOnDefault":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class LegRole:
    """How a credit-linked swap's leg depends on the reference entity's
    default: ``Independent`` (paid whatever happens), ``Contingent`` (paid
    while the entity survives), ``Default`` (paid on default, scaled by the
    loss) or ``Recovery`` (paid on default, scaled by the recovery).
    ``credit_linked_swap`` takes the member or its string."""

    Independent: LegRole
    Contingent: LegRole
    Default: LegRole
    Recovery: LegRole

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["LegRole"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "LegRole":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class DefaultPaymentTime:
    """When a credit-linked swap's default-contingent payment is made:
    ``AtDefault`` (the interval's midpoint), ``AtPeriodEnd`` (the first
    scheduled payment date on or after the default) or ``AtMaturity``.
    ``credit_linked_swap`` takes the member or its string."""

    AtDefault: DefaultPaymentTime
    AtPeriodEnd: DefaultPaymentTime
    AtMaturity: DefaultPaymentTime

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["DefaultPaymentTime"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "DefaultPaymentTime":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class BondStrikeKind:
    """What a bond option's strike is stated as: a ``Clean`` or ``Dirty`` price,
    or a ``Yield``. ``bond_option`` takes the member or its string."""

    Clean: BondStrikeKind
    Dirty: BondStrikeKind
    Yield: BondStrikeKind

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["BondStrikeKind"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "BondStrikeKind":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class YieldConvention:
    """The convention a quoted yield is stated under, by one name.

    A street convention — ``UsStreet``, ``UkGilt``, ``DeGovt``, or the bond's
    own ``Default`` — compounding at the market's frequency; a fixed
    compounding — ``Annual``, ``SemiAnnual``, ``Quarterly``, ``Monthly``,
    ``Continuous``, ``Simple`` — whatever the bond pays; or one of the two
    conventions that are not a discounting relationship, ``Ise`` and
    ``JapaneseSimple``. Every ``yield_convention`` parameter takes the member
    or its spelling (``"ust"``, ``"semiannual"``, ``"jgb"``). A reading that
    needs a single compounding basis, such as a duration, refuses ``Ise`` and
    ``JapaneseSimple`` by name. A member is not equal to its string."""

    Default: YieldConvention
    UsStreet: YieldConvention
    UkGilt: YieldConvention
    DeGovt: YieldConvention
    Annual: YieldConvention
    SemiAnnual: YieldConvention
    Quarterly: YieldConvention
    Monthly: YieldConvention
    Continuous: YieldConvention
    Simple: YieldConvention
    Ise: YieldConvention
    JapaneseSimple: YieldConvention

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["YieldConvention"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "YieldConvention":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

def cms_rate_bond(template: str | Template, coupons: Leg, *, redemption: float = 1.0) -> Instrument:
    """Receive CMS coupons and redeem a fraction of face at maturity."""
def amortising_cms_rate_bond(template: str | Template, coupons: Leg) -> Instrument:
    """Return CMS principal reductions on the corresponding payment dates."""
def generic_bond(
    template: str | Template,
    coupons: Leg,
    *,
    face: float | None = None,
    issue: datetime.date | str | None = None,
    settlement_days: int = 0,
    ex_days: int = 0,
    maturity: datetime.date | str | None = None,
    compounds_per_year: int = 0,
    include_today: bool = False,
) -> Instrument:
    """Build a bond from received coupons or explicit payments including principal."""
def float_float_swap(
    template: str | Template,
    leg1: Leg,
    leg2: Leg,
    *,
    intermediate_exchange: bool = False,
    final_exchange: bool = False,
) -> Instrument:
    """Pair two floating legs with explicit per-period terms and optional principal exchanges."""
def nonstandard_swap(template: str | Template, fixed: Leg, floating: Leg, *, intermediate_exchange: bool = False, final_exchange: bool = False) -> Instrument:
    """Build a swap with explicit per-period terms and optional principal exchanges."""
def nonstandard_swaption(template: str | Template, swap: Instrument, exercise_dates: list[datetime.date | str], *, rebates: list[float] | None = None, rebate_lag: int = 0) -> Instrument:
    """Enter the remaining scheduled swap on exercise. Rebates are signed cash amounts."""
def periodic_cpi_swap(template: str | Template, indexed: Leg, funding: Leg, *, growth_only: bool = True) -> Instrument:
    """Exchange indexed real coupons and CPI principal against IBOR funding."""
def multiple_reset_swap(template: str | Template, fixed: Leg, floating: Leg) -> Instrument:
    """Exchange a fixed strip against multi-reset coupons with explicit compounding."""
def float_float_swaption_on(
    swap: Instrument,
    expiry: datetime.date | str,
    *,
    normal_vol: float,
    direction: Direction | str = "receive",
) -> Instrument:
    """European basis option. Annual normal volatility is decimal. By default receive the spread leg."""

def lattice_convertible(
    bond: FixedRateBond,
    *,
    equity: str,
    conversion_ratio: float,
    conversion_start: datetime.date | str,
    credit_spread: float = 0.0,
    dividend_yield: float = 0.0,
    steps: int = 256,
    calls: list[tuple[datetime.date | str, float]] = ...,
    puts: list[tuple[datetime.date | str, float]] = ...,
    spreads: list[tuple[float, float]] | None = None,
    trigger: float = 0.0,
    protection: float = 0.0,
) -> Instrument:
    """American conversion from conversion_start. Spread and dividend yield are annual decimals. Calls and puts are dated prices per 100 excluding retained coupons. Supply either credit_spread or spreads as (end year, forward spread) pairs. Trigger is the minimum share price for calls and protection the fraction of positive dividends reinvested."""

def convertible_bond(
    bond: FixedRateBond,
    *,
    equity: str,
    conversion_ratio: float,
) -> Instrument:
    """Maturity conversion into conversion_ratio shares per 100 face. Coupons are retained."""

def catastrophe_bond(
    bond: FixedRateBond,
    *,
    intensity: float,
    loss_fraction: float,
) -> Instrument:
    """First event reduces remaining payments by loss_fraction. Intensity is annual ACT/365F."""

def fixed_rate_bond(
    currency: str,
    issue: datetime.date | str,
    maturity: datetime.date | str,
    *,
    coupon: float,
    frequency: Frequency | str,
    day_count: DayCountFraction | str,
    face: float = 100.0,
) -> FixedRateBond:
    """A fixed-rate bullet bond: ``coupon`` paid at ``frequency`` on ``day_count``,
    redeeming ``face`` at maturity. Its readings — price, yield, durations,
    accrued, amortisation — are methods of the bond it returns.

    A function, as every other product is built; ``FixedRateBond`` is the type
    it returns."""
class FixedRateBond:
    """A fixed-rate bullet bond — the underlying of the bond-linked products."""

    def with_penultimate_coupon(self, penultimate: datetime.date | str) -> FixedRateBond:
        """This bond with its last regular coupon on `penultimate`: the grid
        anchored there and a short or long final period to maturity, accruing
        by the ICMA split (notional periods forward from `penultimate`) under
        ACT/ACT ICMA."""
    def with_first_coupon(self, first_coupon: datetime.date | str) -> FixedRateBond:
        """This bond with its first coupon on `first_coupon`: a long first period
        where it falls more than a period after issue, accruing by the ICMA
        split under ACT/ACT ICMA.
        """
    def with_ex_div(self, days: int, day_type: DayType | str = "business") -> FixedRateBond:
        """This bond trading ex-dividend `days` before each coupon, counted in
        `day_type` days (`Business` on the currency's settlement calendar, or
        `Calendar`): a buyer settling strictly after a coupon's ex-dividend
        date forgoes it, and accrued turns negative. Settlement **on** the
        ex-dividend date is still cum-dividend."""
    def ex_div_date(self, coupon_date: datetime.date | str) -> datetime.date | None:
        """The ex-dividend date of the coupon paying on `coupon_date`, or `None`
        for a bond with no ex-dividend rule."""
    def forgone_coupon_date(self, settlement: datetime.date | str) -> datetime.date | None:
        """The coupon date a buyer settling on `settlement` forgoes, or `None`
        when the bond trades cum-dividend then."""
    def is_ex_div(self, settlement: datetime.date | str) -> bool:
        """Whether the bond trades ex-dividend at `settlement`."""
    def with_end_of_month(self, end_of_month: bool = True) -> FixedRateBond:
        """This bond with its coupon grid rolled on the calendar end of the
        month. Takes effect only when the maturity is the last day of its
        month: every coupon date is then the last day of the month a whole
        number of periods before maturity (a 30 November maturity pays on
        31 May; a 28 February one reaches 29 February in a leap year), where
        the default keeps the maturity's day of month. Precedes
        `with_amortisation`."""
    def currency(self) -> str:
        """The bond's currency code."""
    def maturity(self) -> datetime.date | None:
        """The redemption date."""
    def coupon(self) -> float:
        """The annual coupon rate."""
    def face(self) -> float:
        """The face amount."""
    def instrument(self) -> Instrument:
        """This bond as an instrument — the callable with an empty exercise
        schedule — so a bullet books, values and tables without naming the
        callable; `callable_bond(bond, [])` is the same instrument."""
    def issued_by(self, issuer: str) -> Instrument:
        """This bond as an instrument valued risky on `issuer`'s credit:
        survival-weighted flows plus recovery of face; `callable_bond(bond, [], issuer=issuer)` is the same."""
    def npv(self, market: MarketContext) -> float:
        """The bond's value against `market`, through `instrument()`."""
    def cashflow_records(self, market: MarketContext) -> Records:
        """The bond's cashflow table against `market`, through `instrument()`."""
    def with_payment_calendar(
        self, calendar: Calendar, business_day_convention: BusinessDayConvention | str = "FOLLOWING"
    ) -> FixedRateBond:
        """This bond paying on `calendar` under `business_day_convention` — the payment
        calendar and payment convention, both separate from the accrual
        schedule. The accrual does not move; only the date each flow is paid
        and discounted on rolls."""

    def with_settlement_lag(self, days: int, calendar: Calendar) -> FixedRateBond:
        """This bond settling `days` business days on `calendar` after it
        trades. `bonds.z_spread` reads it."""
    def settlement_date(self, trade_date: datetime.date | str) -> datetime.date:
        """The date a trade on `trade_date` settles on: the settlement lag walked
        from it, never before issue."""
    def with_accrual_adjustment(
        self, calendar: Calendar, business_day_convention: BusinessDayConvention | str = "FOLLOWING"
    ) -> FixedRateBond:
        """This bond accruing over boundaries rolled on `calendar` under
        `business_day_convention` — issue, every coupon date and maturity. Opt-in: the
        default accrues unadjusted. Kept on the bond, so a schedule built
        afterwards rolls too; set it before `with_amortisation`."""
    def payment_date(self, accrual_end: datetime.date | str) -> datetime.date:
        """The date an accrual ending on `accrual_end` is paid."""
    def with_amortisation(self, outstanding: list[float]) -> FixedRateBond:
        """This bond with a notional profile: one fraction of the original face
        per coupon period, starting at 1, positive and never rising. Every
        price and flow stays per 100 of the original face; `per_current_face`
        restates one as the market's per-current-face quote.
        """
    def is_amortising(self) -> bool:
        """Whether any principal is repaid before maturity."""
    def outstanding_fraction(self, date: datetime.date | str) -> float:
        """The fraction of the original face alive on `date`."""
    def current_face(self, date: datetime.date | str) -> float:
        """The face alive on `date`."""
    def per_current_face(self, amount: float, date: datetime.date | str) -> float:
        """An amount per 100 of the original face restated per 100 of the face
        alive on `date` — the market's quote for an amortiser. Raises at or
        after maturity."""
    def per_original_face(self, amount: float, date: datetime.date | str) -> float:
        """The inverse: per 100 of the current face restated per 100 of the
        original, which the pricing methods take."""
    def flows(
        self, settlement: datetime.date | str, day_count: DayCountFraction | str | None = None
    ) -> Records:
        """The flows still to pay after `settlement`, per 100 face, as a table:
        each flow's `accrual_end` (the period that earned it), `payment_date`,
        `time` from settlement — on the bond's own axis, in its periods under
        ACT/ACT ICMA, or on `day_count` where one is named — and `amount`
        (coupons and the redemption, a forgone coupon removed)."""
    def accrued(self, settlement: datetime.date | str) -> float:
        """The coupon accrued per 100 of face at `settlement`."""
    def price(
        self,
        yield_: float,
        settlement: datetime.date | str,
        price_basis: PriceBasis | str = "clean",
        yield_convention: YieldConvention | str = "Default",
        day_count: DayCountFraction | str | None = None,
    ) -> float:
        """The price per 100 face at `yield_`.

        ``price_basis`` is ``clean`` or ``dirty`` and defaults to **clean**, which is
        what a market means by a bond's price; ``dirty`` is the all-in figure
        and differs by the accrued interest.

        ``yield_convention`` names a yield basis — ``default``/``own``, the
        street names ``ust``/``gilt``/``bund``, an explicit
        ``annual``/``semiannual``/``quarterly``/``monthly``, or
        ``continuous``/``simple`` — or one of the two conventions that are not
        the ordinary pricing body: ``ise`` and ``jgb``. The two axes are
        independent: every convention serves both bases. ``default`` on a
        bond booked from a specification with a calculation type quotes on
        that type's method: simple interest for a bill (990, 1280),
        compounding with a simple final period for Turkish and South African
        bonds (1014, 368).
        """

    def yield_(
        self,
        price: float,
        settlement: datetime.date | str,
        price_basis: PriceBasis | str = "clean",
        yield_convention: YieldConvention | str = "Default",
        day_count: DayCountFraction | str | None = None,
    ) -> float:
        """The yield ``price`` implies — the inverse of :meth:`price`.

        Spelled with a trailing underscore because ``yield`` is a Python
        keyword. The axes are as on :meth:`price`.
        """

    def yield_moments(
        self, yield_: float, settlement: datetime.date | str, yield_convention: YieldConvention | str = "Default", day_count: DayCountFraction | str | None = None
    ) -> YieldMoments:
        """The dirty price and its first two yield derivatives from one pass."""
    def modified_duration(
        self, yield_: float, settlement: datetime.date | str, yield_convention: YieldConvention | str = "Default", day_count: DayCountFraction | str | None = None
    ) -> float:
        """The modified duration at `yield_`: the price's relative sensitivity to
        the yield, `−(1/P)·dP/dy`, under the named yield convention.
        """
    def macaulay_duration(
        self, yield_: float, settlement: datetime.date | str, yield_convention: YieldConvention | str = "Default", day_count: DayCountFraction | str | None = None
    ) -> float:
        """Macaulay duration at `yield_`: the PV-weighted mean time to the bond's
        remaining flows.
        """
    def convexity(
        self, yield_: float, settlement: datetime.date | str, yield_convention: YieldConvention | str = "Default", day_count: DayCountFraction | str | None = None
    ) -> float:
        """Convexity at `yield_`: `P″/P`."""
    def dv01(
        self, yield_: float, settlement: datetime.date | str, yield_convention: YieldConvention | str = "Default", day_count: DayCountFraction | str | None = None
    ) -> float:
        """DV01 per 100 face at `yield_`."""
    def money_dv01(
        self, yield_: float, settlement: datetime.date | str, yield_convention: YieldConvention | str = "Default", day_count: DayCountFraction | str | None = None
    ) -> float:
        """DV01 in money at the bond's own face."""
    def money_duration(
        self, yield_: float, settlement: datetime.date | str, yield_convention: YieldConvention | str = "Default", day_count: DayCountFraction | str | None = None
    ) -> float:
        """Money duration at the bond's own face: modified duration times the
        money price.
        """

class BondFitRow:
    """One bond's place in a parametric curve fit."""

    @property
    def maturity(self) -> datetime.date:
        """The bond's maturity, its identity in the report."""
    @property
    def market_clean(self) -> float:
        """The clean price the bond was quoted at."""
    @property
    def model_clean(self) -> float:
        """The clean price the fitted curve gives it."""
    @property
    def yield_misfit(self) -> float:
        """Model yield less market yield — a price miss with the bond's own
        duration already divided out."""

class Records:
    """A table of results: named columns of equal length, each carrying its kind.

    Returned by every reading taken against market data. ``to_dict`` and
    ``to_rows`` are readings of the same table; ``to_polars`` and ``to_pandas``
    build a dataframe with a **declared** schema rather than an inferred one,
    which is what the column kinds are carried across the boundary for.

    ``len`` counts **rows** while ``[...]`` takes a **column name**, and the
    table refuses to be iterated rather than choose between the two axes:
    pandas iterates column names and polars iterates columns, so any choice
    made here would surprise whichever a caller arrived from. Call ``to_rows``
    or ``to_records`` for rows, ``columns`` or ``to_dict``.

    Code outside the library builds one with ``Records(columns, kinds=None)``:
    ``columns`` maps each name to its values, every column of one length. A
    column's kind is read from its values (``str`` is text, ``int`` and
    ``float`` a number, ``datetime.date`` a date) and a column holding more
    than one kind is refused. ``None`` is an absent cell, kept as the library
    keeps one: ``nan`` in a number column, ``None`` in a date column, the
    empty string in a text column. ``kinds`` maps a name to ``"text"``,
    ``"number"`` or ``"date"`` for a column that is empty or holds only
    ``None``.
    """

    def __init__(
        self,
        columns: dict[str, list[Any]],
        kinds: dict[str, ColumnKind | str] | None = None,
    ) -> None: ...
    @property
    def columns(self) -> list[str]:
        """The column names, in the order the producing frame wrote them."""
    @property
    def column_kinds(self) -> list[ColumnKind]:
        """Each column's kind — `"text"`, `"number"` or `"date"` — in column order.

        What a caller building their own frame needs, and what the two
        dataframe readings declare their schema from.
        """
    def __len__(self) -> int:
        """How many rows the table holds."""

    def __getitem__(self, name: str) -> list[Any]:
        """One column's values. A non-string key is refused by name."""

    def __iter__(self) -> None:
        """Refused: call ``to_rows``, ``columns`` or ``to_dict``."""

    def __repr__(self) -> str: ...
    def __str__(self) -> str:
        """The table rendered for reading, so ``print(records)`` shows it: a
        header, a rule, one line per row. Text and dates sit left, numbers
        right with thousands separators; a numeric column prints two decimals
        when its largest magnitude is at least a thousand and six otherwise."""

    def where(
        self,
        **equals: str | float | datetime.date | None | Iterable[str | float | datetime.date | None],
    ) -> Records:
        """The rows whose cells equal every value given, as a table of the same
        columns: ``report.where(measure="PAR_LADDER")``, ``flows.where(leg=0.0,
        kind="Fixed")``. Several columns are matched together, a row kept only
        where all of them agree; no keyword keeps every row.

        A list, tuple or set of values keeps the rows matching **any** of
        them: ``report.where(measure=["DV01", "PAR_DV01"])``.

        A text column is matched by a ``str``, a numeric one by a number (exact
        equality), a date one by a ``datetime.date`` or ``None`` for the rows
        that carry none. A name the table does not hold raises ``KeyError``
        listing the columns it does; a value of the wrong kind raises
        ``TypeError`` naming the column's kind, rather than matching nothing.
        """
    def one(self, column: str) -> Any:
        """The one cell under `column` of a table of exactly one row:
        ``report.where(measure="DV01").one("value")``.

        A table of no rows or of several raises ``ValueError`` saying how many
        it holds rather than handing back the first. A name the table does not
        hold raises ``KeyError`` listing the columns it does.
        """
    def to_dict(self) -> dict[str, list]:
        """The table as a mapping of column name to list of values.

        `Text` becomes `str`, `Number` `float`, and `Date` `datetime.date` with
        `None` where a row has none. An absent number is `nan`, not `None`:
        the cell belongs to a numeric column and keeping it numeric is what
        stops the column changing type around it.
        """
    def to_rows(self) -> list[tuple]:
        """The table as a list of row tuples, each in column order."""
    def to_records(self) -> list[dict[str, Any]]:
        """The table as a list of rows, each a mapping of column name to cell
        in column order: the reading a caller loops over by **name**, which a
        table gaining a column does not break as it breaks a tuple unpacked by
        position. Each cell is at the type `to_dict` gives it."""
    def to_map(self, key: str, value: str) -> dict[Any, Any]:
        """One column keyed by another: ``{key cell: value cell}`` in row
        order — ``report.where(measure="PAR_LADDER").to_map("label", "value")``
        is the ladder by tenor. Each cell is at the type `to_dict` gives it.

        A key that repeats raises ``ValueError`` naming it rather than keeping
        the last row: narrow the table with ``where(...)`` first. A name the
        table does not hold raises ``KeyError`` listing the columns it does.
        """
    def to_polars(self) -> Any:
        """The table as a `polars.DataFrame`, built with a **declared** schema.

        Raises:
        `ImportError` naming the `helixio[polars]` extra when polars is absent.
        """
    def to_pandas(self) -> Any:
        """The table as a `pandas.DataFrame`, with **declared** dtypes.

        A date column becomes `datetime64[ns]` with `NaT` where absent, rather
        than the `object` column pandas infers from `datetime.date` values.

        Raises:
        `ImportError` naming the `helixio[pandas]` extra when pandas is absent.
        """
    def to_csv(self, path: str) -> None:
        """Writes the table to `path` as CSV — a header row, then one line per row.

        Imports nothing. Writing a text format through a dataframe library
        would make a plain `to_csv` the one call in this package that needs a
        dependency, which is what this avoids.

        Raises:
        `OSError` if the file cannot be written.
        """

class MarketContext:
    """The market a valuation is priced against: reference data with no date
    (recipes, counterparties, meeting schedules, the data source), one fixing
    history, and a snapshot per date — at one of which the market is."""

    def __copy__(self) -> MarketContext: ...
    def __deepcopy__(self, memo: dict) -> MarketContext: ...
    def __init__(self, as_of: datetime.date | str | None = None) -> None: ...
    def as_of(self) -> datetime.date | None:
        """The date this market is at, or `None` for an undated market."""
    def on(self, date: datetime.date | str) -> MarketContext:
        """This market at `date`, its other snapshots kept."""
    def dates(self) -> list[datetime.date]:
        """The dates this market holds a snapshot for."""
    def without(self, date: datetime.date | str) -> MarketContext:
        """This market without its snapshot at `date`."""
    def fixing_history(self) -> Records:
        """Every version of every print, as `index, date, known_on, source,
        value`; `source` is `"fetched"` or `"pinned"`, a pin read over any
        fetched version."""
    def data_source(self) -> object | None:
        """The object this market fetches from, or `None` where it is offline
        or none was set."""
    def with_data_source(self, source: object | None) -> MarketContext:
        """This market fetching from `source` — any object with
        `fetch(demand, as_of)`, and `recipes(ask)` where it serves recipes — or,
        with `None`, offline: it never fetches."""
    def with_curve_helpers(
        self,
        calibration_instruments: list[CalibrationInstrument | tuple[datetime.date | str, Instrument, float]],
        *,
        notional: float = 1.0,
        interpolation: Interpolation | str = "loglinear",
        tolerance: Tolerance | None = None,
    ) -> MarketContext:
        """This market with every curve a list of helpers solves pinned under
        its roles. A helper is a ``CalibrationInstrument`` from ``calibration.helpers`` (or
        ``par_calibration_instruments``, ``cross_currency_calibration_instruments``, ``bond_calibration_instrument``); the calibration instruments are
        grouped by the curve each solves — an overnight index's calibration instruments pin
        ``discount(ccy)`` and ``projection(index)`` as one curve, a term
        index's pin its projection over the discount this market holds, a
        deposit's pin ``discount(ccy)``, a tenor basis calibration instrument pins its spread
        leg's projection over the held discount and base projection, a
        cross-currency basis calibration instrument pins the quoted leg's collateral discount —
        solved in turn, or together where one group reads a curve another
        solves. Two calibration instruments on one pillar raise ``ValueError`` naming both; a
        held curve this market lacks raises ``MissingMarketInputError`` naming
        it. ``with_recipe_quotes`` is this verb on the helpers a quote sheet
        binds to.
        """
    def with_recipe_quotes(
        self,
        key: str,
        quotes: dict[str, dict[_Locator, float | tuple[float, float]]],
        *,
        notional: float = 1.0,
        interpolation: Interpolation | str = "loglinear",
        tolerance: Tolerance | None = None,
    ) -> MarketContext:
        """This market with the curves its recipe for ``key`` describes solved
        from ``quotes`` and pinned. ``quotes`` is the sheet as a desk reads it,
        ``{template: {locator: value}}``: a locator is a tenor (``"4Y"``), a
        contract code (``"SEP27"``), a decision date, or a window spelled
        ``"2026-10-29 - 2026-12-10"``, ``"SEP27 - DEC27"`` or as a ``(start,
        end)`` pair of dates or codes; the sheet is the grid. A rate future's
        value is its price, or ``(price, convexity)`` to state the convexity
        adjustment as a decimal rate: the curve fits the futures rate less it,
        and a price alone is an adjustment of zero. A template the
        recipe does not list raises ``ValueError`` naming the listed ones; a
        locator shape the template cannot take raises ``ValueError`` naming
        the shape it takes; an adjustment on a template that is not a rate
        future raises ``ValueError`` naming the template.
        """
    def demand(self, book: Book) -> Demand:
        """What `book` needs from outside to price on this market: the quote
        strips its curves' recipes name, the fixings its resets read, the FX
        spots its currencies convert through, and the curves no recipe builds.
        What this market already holds is not demanded."""
    def demand_of(self, keys: list[tuple[str, str]]) -> Demand:
        """What a source must answer for this market to hold `keys` — a list of
        `(kind, key)` pairs spelled as `contents()` lists them — with no book.
        The kinds are `discount`, `projection`, `fx`, `fixing`
        (`SERIES@YYYY-MM-DD`), `equity_spot`, `future_price`, `security` and
        `bond_quote`; any other raises `ValueError` naming it. A key this
        market already holds is not demanded, and a `security` key demands
        nothing here: `fetch` fills it from the source's `securities(ask)`."""
    def fetch(self, what: Book | list[tuple[str, str]]) -> MarketContext:
        """This market with what it lacks fetched from its data source, in one
        call: `what` is a `Book` — everything its trades read — or a list of
        `(kind, key)` pairs spelled as `contents()` lists them
        (`[("discount", "USD"), ("fx", "EUR/USD")]`). The source's recipes
        where it serves them, the demand, one `fetch`, and the build. The
        receiver is unchanged. A `security` key, and the security of a
        `bond_quote` key the market does not hold, is asked of the source's
        `securities(ask)` first, so a quote's bond is held before its spread
        is solved; an identifier it does not answer raises `SnapshotError`
        naming it under the `security` family, before any `fetch`.

        Where nothing is missing no source is called. With no source, or
        offline, every demanded input is a gap. Raises `SnapshotError` whose
        `gaps` names every gap at once, `SourceError` with the source's own
        exception as its `__cause__`, and `ValueError` for a kind no source
        serves — before any call."""
    def refresh(self) -> MarketContext:
        """This market with every input it fetched at its date asked of its
        data source again and rebuilt from the new answer, in one call. The
        receiver is unchanged, as are the snapshots at other dates. A source
        with a `refresh(demand, as_of)` method is asked through it, and any
        other through `fetch`; a bond quote that answer leaves out is asked of
        `refresh_securities(ask)`, or `securities(ask)`, where the source has
        one.

        An input pinned after it was fetched is neither asked nor replaced.
        Recipes are not asked again. A fixing printed differently replaces the
        version this date learnt. Where the market fetched nothing at its date
        no source is called. With no source, or offline, every fetched input
        is a gap. Raises `SnapshotError` whose `gaps` names every input no
        longer answered, and `SourceError` with the source's own exception as
        its `__cause__`."""
    def with_recipes_from(self, book: Book, source: object) -> MarketContext:
        """This market with the recipes `source.recipes(ask)` holds for
        `book`'s keys joined in — only for keys this market's own recipes do
        not set. The first step of `snapshot`."""
    def with_securities(self, securities: list[BondSpec]) -> MarketContext:
        """This market holding `securities` in its security master, each under
        its own identifier with its aliases resolving to it; a security
        already held under an identifier is replaced. Reference data: an
        undated market takes it and every date sees it. An identifier that
        already names a different security raises `ValueError` naming both."""
    def security(self, id: str) -> BondSpec:
        """The specification held under `id`, a canonical identifier or an
        alias. Raises `MissingMarketInputError` naming `id` where none is
        held; `try_security` hands back `None` instead."""
    def try_security(self, id: str) -> BondSpec | None:
        """The specification held under `id`, or `None` where the market holds
        none: absence as an ordinary answer, as `try_fixing` gives it."""
    def with_bond_quote(self, id: str, value: float, measure: BondMeasure | str) -> MarketContext:
        """This market holding `value` as the quote of the security `id` — a
        canonical identifier or an alias — and the flat security spread that
        quote implies pinned under the security's canonical identifier, so a
        bond built with `security_spread=<that identifier>` values to the
        quote.

        `measure` says what `value` is: `"clean"` or `"dirty"`, a price per
        100 face at the bond's settlement date; `"yield"`, a decimal on the
        security's own yield convention; or `"spread"`, a decimal pinned as it
        is. A price or a yield is solved as `bonds.z_spread` solves it, over
        the discount curve of the bond's currency, which this market must
        hold; pinning that curve again solves the spread again from the held
        quote.

        The derived spread is flat, so it reports no security-spread risk; pin
        a dated curve with `with_security_spread` for that.

        Raises `MissingMarketInputError` naming `id` where no security is held
        under it, or naming the currency's discount curve where the market
        does not hold it; `ValueError` for a measure that is none of the
        four."""
    def bond_quote(self, id: str) -> tuple[float, BondMeasure]:
        """The quote held for the security `id` — a canonical identifier or an
        alias — as `(value, measure)`, the measure `"clean"`, `"dirty"`,
        `"yield"` or `"spread"`. Raises `MissingMarketInputError` naming `id`
        where the market holds no quote for it; `try_bond_quote` hands back
        `None` instead."""
    def try_bond_quote(self, id: str) -> tuple[float, BondMeasure] | None:
        """The quote held for the security `id` as `(value, measure)`, or
        `None` where the market holds none."""
    def bond(self, id: str) -> MarketBond:
        """The bond held, or fetchable, under `id` — an ISIN, a FIGI, a ticker
        or any alias — at this market's date, as `bonds([id])` resolves it.
        This market is unchanged; the `bonds.MarketBond` returned holds the
        market it built.

        Raises:
        As `bonds`."""
    def bonds(self, ids: list[str]) -> list[MarketBond]:
        """One `bonds.MarketBond` per identifier, in the order asked. What this
        market lacks is fetched from its own data source in two calls at
        most, however many bonds are asked: the statics it does not hold
        (its `securities(ask)`), then one `fetch` of the discount curve of
        every currency it does not hold and the quote of every bond with
        neither a quote nor a pinned spread. Where it holds everything, no
        source is called. This market is unchanged.

        Raises:
        `PricingError` on an undated market, before any call; `SnapshotError`
        whose `gaps` names every unanswered identifier under the `security`
        family, or every unanswered curve and quote, at once; `SourceError`
        where a source raised; the market's own refusal where a quote binds
        no spread."""
    def last_fetch(self) -> Records:
        """What this market's last fetch asked for and got: `family`, `key`,
        `status` (`answered`, `missing`, `absent`, `unbound`) and `reason` —
        written by `fetch` and by `with_securities_from`, and empty on a
        market no fetch built. A book keeps its own in `Book.last_fetch`."""
    def with_securities_from(
        self, ids: list[str], source: object | None = None, quotes: bool = True
    ) -> MarketContext:
        """This market with the securities `source.securities(ask)` holds for
        `ids` in its master; `source` omitted is the market's own data source.
        Only identifiers the market does not already hold are asked for. An
        unanswered identifier raises `SnapshotError` whose `gaps` lists every
        one; a raising source, `SourceError`; a specification the bond builder
        refuses, `ValueError` naming it.

        With `quotes` (the default), on a dated market, each identifier named
        whose security has neither a held quote nor a pinned spread also gets
        its quote at the market's date, bound as `with_bond_quote` binds it:
        `ask.quotes_as_of` is that date, quotes the source answers in a
        `SecurityAnswer` are bound directly, and the rest are asked of the
        market's own data source in one `fetch`. An undated market, and
        `quotes=False`, fill reference data only. A quote that cannot be bound
        does not lose the reference data: `last_fetch()` lists each
        identifier under the `bond_quote` family as `answered`, `missing` or
        `unbound` with the reason. No curve is ever fetched here."""
    def with_market_data(self, demand: Demand, data: MarketData) -> MarketContext:
        """This market with what `data` carries of `demand` built in, or a
        `SnapshotError` naming every gap. The receiver is unchanged; where an
        async source hands back what it awaited."""
    def recipe_calibration_instruments(
        self,
        key: str,
        quotes: dict[str, dict[_Locator, float | tuple[float, float]]],
        *,
        notional: float = 1.0,
    ) -> list[CalibrationInstrument]:
        """The helpers ``quotes`` binds to under this market's recipe for
        ``key``, in sheet order and unsolved, each built on ``notional`` — what
        ``with_recipe_quotes`` solves, for checking that every quote reprices on
        the market it marked. ``with_recipe_quotes(key, quotes)`` is
        ``with_curve_helpers(recipe_calibration_instruments(key, quotes))``. Refuses exactly as
        ``with_recipe_quotes`` does, with the same ``ValueError``. A quote the
        recipe drops as overlapping an earlier segment is not among them.
        """
    def dropped_quotes(self) -> Records:
        """The quotes each recipe-built curve was solved without, as
        overlapping an earlier segment of its recipe: one row per quote, with
        `curve` (the discount curve the recipe solved, as `curve()` spells
        it), `template`, `locator`, `value`, `overlapped_by` (the kept quote
        whose pillar it overlaps) and `handover` (that pillar). Empty where no
        recipe build dropped a quote, and for a curve pinned again since.

        A recipe takes its discount segments in order, and an earlier segment
        wins: a quote starting after spot (a meeting window, a future) is kept
        only if it starts on or after the last pillar the earlier segments
        keep, and one starting at spot (a deposit, a swap) only if it matures
        after it. A recipe states this as its `overlap` setting: `"trim"`, the
        default; `"refuse"` raises instead; `"allow"` binds every quote.
        """
    def with_discount(
        self, currency: str, curve: DiscountCurve, *, collateral: str | None = None
    ) -> MarketContext:
        """Pins `curve` as the discount curve for cash flows in `currency` under
        `collateral`, a currency code: the currency's own curve where
        `collateral` is omitted or is `currency`, the key
        `{currency}-CSA-{collateral}` otherwise. A curve dated off the market
        raises `ValueError` naming the key."""
    def with_projection(
        self, index: str | Index, curve: DiscountCurve
    ) -> MarketContext:
        """Pins `curve` as the projection curve for `index`.

        `index` is either a registry code — checked, and refused naming the
        registered set if it names nothing — or an `Index`, which has already
        established what it is and needs no lookup. An index built from
        conventions is therefore pinnable without being registered first; the
        check exists to catch a mistyped string, and a value is not one.
        """
    def with_repo_curve(self, key: str, curve: DiscountCurve) -> MarketContext:
        """Pins `curve` as the repo (financing) curve under `key`."""
    def with_repo_spread(
        self, key: str, spread: RepoSpreadCurve | DiscountCurve, over: str
    ) -> MarketContext:
        """Pins `spread` under `repo(KEY)` declared over `over` — a discount key
        spelled `discount(USD)` or another repo key spelled `repo(USD)` — so a
        special sits over GC and GC over the overnight curve. Resolving the key
        adds the spreads in simple-rate space, `1/P = 1/P_base + sum(s * tau)`;
        the base's risk stays on its own axis and each spread's lands on the
        repo axis. `spread` is a `RepoSpreadCurve`, or a curve read back from
        `curve("repo(KEY)")`.
        """
    def repo_base(self, key: str) -> str | None:
        """The key `repo(KEY)` is declared over, or `None` for a whole repo
        curve or an absent key."""
    def with_security_spread(self, key: str, curve: SpreadCurve) -> MarketContext:
        """Pins `curve` as the security spread under `key` — dated or flat."""
    def with_credit_curve(
        self, reference: str, curve: SurvivalCurve, recovery: float | None = None
    ) -> MarketContext:
        """Pins the survival curve under `reference` — a credit identity spelled
        `ENTITY/SENIORITY/DOCCLAUSE/CCY` for a single name
        (`"ACME/SeniorUnSec/XR14/USD"`) or `FAMILY.SERIESvVERSION` for an index
        (`"CDX.NA.IG.46v1"`) — with its market recovery when given. A bare
        entity raises `ValueError`: the identity fills no tier or clause in, so
        two curves on one issuer cannot collide."""
    def with_credit_quotes(
        self,
        reference: str,
        quotes: list[tuple[Period | str, float, CreditQuoteKind | str]],
        *,
        recovery: float,
        coupon: float | None = None,
    ) -> MarketContext:
        """This market with the survival curve a ladder of CDS quotes implies
        pinned under `reference`, with `recovery` — the build a fetch runs for a
        credit curve a source answers, with the quotes in hand and no source.

        `quotes` is a list of `(tenor, quote, kind)` in increasing tenor, as
        `MarketData(credit=...)` takes them: `"spread"` a par spread,
        `"quoted"` a quoted (conventional) spread, `"upfront"` a fraction of
        notional, positive where the protection buyer pays. `coupon` is the
        running coupon the upfronts and quoted spreads are quoted against,
        required where the ladder holds either. Each tenor is the standard
        contract of the identity on this market's date — an index series on
        its own maturity — solved on the own-collateral discount curve of the
        curve's currency, which the market must hold.

        A quoted spread is converted to an upfront first (`quoted_to_upfront`)
        and pinned as that upfront: a `credit_quotes(...)` scenario on the
        curve moves upfronts for those tenors, not spreads.

        Replaces a curve already held under `reference`. Raises `ValueError` for
        a ladder that states no curve or a market without the discount curve,
        and `CalibrationError` naming the curve where the ladder does not
        solve."""
    def quoted_to_upfront(
        self, reference: str, tenor: Period | str, spread: float, *, coupon: float, recovery: float
    ) -> float:
        """The upfront a quoted (conventional) `spread` means for the standard
        contract of `reference` at `tenor`, carrying `coupon`: a fraction of
        notional, positive where the protection buyer pays.

        The market's conversion: the one flat hazard at which the contract
        struck at `spread` is worth nothing at `recovery`, and the upfront of
        the contract at `coupon` on it, discounted on the own-collateral curve
        of the curve's currency. It is what a fetch does to a `"quoted"`
        entry. Pins nothing. Raises `ValueError` for a number that is not one,
        a recovery outside `[0, 1)`, a tenor the contract does not have, or a
        market without the discount curve."""
    def upfront_to_quoted(
        self, reference: str, tenor: Period | str, upfront: float, *, coupon: float, recovery: float
    ) -> float:
        """The quoted (conventional) spread an `upfront` means for the standard
        contract of `reference` at `tenor`, carrying `coupon`: the inverse of
        `quoted_to_upfront`, on the same flat hazard. Pins nothing, and raises
        as it does."""
    def with_inflation_curve(
        self, index: str | Index, curve: InflationCurve
    ) -> MarketContext:
        """Pins `curve` as the index-level curve for inflation `index`."""
    def with_cms_spread_correlation(
        self, index: str, other: str, correlation: float | CmsSpreadCorrelationCurve
    ) -> MarketContext:
        """Pins the correlation between two swap indices' rates — what a CMS
        spread coupon booked with `correlation="Market"` on those indices reads
        — on the correlation axis. `index` and `other` are swap-index codes
        (`"EUR-EURIBOR-6M-IRS-10Y"`), in either order. `correlation` is a number
        (the flat mark, one risk parameter) or a `curves.CmsSpreadCorrelationCurve`
        by option expiry (one per pillar, read at each coupon's fixing). A
        correlation outside `[-1, 1]` raises `ValueError`."""
    def with_basket_correlation(self, key: str, correlation: float) -> MarketContext:
        """Pins a basket's asset correlation under `key` — what an nth-to-default
        basket booked with `correlation_key=key` reads — as one risk parameter on
        the correlation axis. A correlation outside `[0, 1)` raises `ValueError`."""
    def with_base_correlation(self, credit_index: str, curve: BaseCorrelation) -> MarketContext:
        """Pins `curve` as the base-correlation skew for the credit index
        `credit_index`, spelled `FAMILY.SERIESvVERSION` (`"CDX.NA.IG.46v1"`);
        another spelling raises `ValueError`."""
    def with_recovery_floor(self, credit_index: str, floor: float) -> MarketContext:
        """Pins a credit index's Amraoui-Hitier recovery floor — what a tranche
        booked with `recovery_floor="Market"` on that index reads — as one risk
        parameter on the recovery axis. `credit_index` is the index the base
        correlation is keyed by (`"CDX.NA.IG.46v1"`). A floor outside `[0, 1)`
        raises `ValueError`."""
    def with_copula_dof(
        self, credit_index: str, factor_dof: float, idiosyncratic_dof: float
    ) -> MarketContext:
        """Pins a credit index's double-t degrees of freedom — what a tranche
        booked with `factor_dof="Market", idiosyncratic_dof="Market"` on that
        index reads — as two risk parameters on the correlation axis. A degree
        of freedom not above 2 raises `ValueError`."""
    def fixing(self, index: str, date: datetime.date | str) -> float:
        """The rate `index` fixed at on `date`.

        Raises when the observation was never published, naming both — a
        historical reset that should have been observed and was not is a data
        problem, and returning a zero or projecting one hides it. Use
        `try_fixing` where absence is an ordinary answer.

        The key is the one the observation was pinned under, which is also the
        one the pricer reads: a coupon carries the index string its leg was built
        from, and the store is keyed by that string literally. Reading under a
        different spelling of the same index would hand back a number the pricer
        could not find.
        """
    def try_fixing(self, index: str, date: datetime.date | str) -> float | None:
        """The rate `index` fixed at on `date`, or `None` if it was never published.

        For deciding *whether* a reset has been observed, where absence is an
        ordinary answer rather than a failure. The distinction the core draws
        between absent and failed survives the crossing.
        """
    def fixings(self) -> Records:
        """Every pinned observation, as `(index, date, value)`.

        The shape `with_fixings` accepts, so the pair round-trips: a market's
        observations can be read out and pinned back unchanged.
        """
    def with_meetings(self, schedule: MeetingSchedule) -> MarketContext:
        """This market carrying `schedule` as the bank's calendar of
        decisions: reference data, not a market input, so it moves no value
        and leaves equality untouched. A policy window opened on one of its
        effective dates is named by that decision on the curve, in risk rows
        and in the par ladder; where none is pinned the seeded schedule
        answers.
        """
    def try_meetings(self, bank: CentralBank | str) -> MeetingSchedule | None:
        """The schedule pinned for `bank`, the seeded one where none is, or
        `None` for a bank with neither."""
    def meetings(self, bank: CentralBank | str) -> MeetingSchedule:
        """As `try_meetings`, refusing where the market carries none: a
        `PricingError` naming the key and how to carry it."""
    def recipes(self) -> Records:
        """How the curves this market does **not** hold would be built, as
        `(key, curve, role, template, window)`.

        One row per recipe segment, plus one per projection source. The `key`
        column carries the canonical collateral spelling, so every listed row
        is addressable through `recipe` rather than merely readable. A bare
        market lists the shipped base.
        """
    def contents(self) -> list[tuple[str, str]]:
        """Every stored input's identifier, as `(kind, key)` pairs.

        The kinds name the pins that fill the stores, so a row reads as the call
        that would put it back, and the keys are the spellings a risk row prints
        and a scenario leg parses — so every listed row is **addressable**, not
        merely readable.

        Recipes are not listed: they describe curves this market does *not*
        hold, and are read through `recipes()` and `recipe(key)`. The `as_of`
        date is not a row either — every market has one, so it is a property of
        the listing rather than an entry in it, and `as_of()` reports it.
        """
    def with_discount_via(self, currency: str, via: str, *, collateral: str) -> MarketContext:
        """Cash flows in `currency` under `collateral` discounted through hub
        currency `via`: `discount({currency}-CSA-{collateral})` reads
        `D(collateral) · D(currency under via) / D(collateral under via)`,
        composed at pricing from those three keys, so a later pin of a source
        moves it and its risk lands on the sources.

        Raises:

        `ValueError` where `via` is `collateral`, which reads the key through
        itself. `via` may be `currency`: the collateral switch,
        `D(collateral) · D(currency) / D(collateral under currency)`.
        """
    def discount_via(self, currency: str, *, collateral: str) -> str | None:
        """The hub `currency` under `collateral` was declared derived through
        (`with_discount_via`), or `None` for a curve held any other way —
        beside its `discount` row in `contents()`, what declares it again."""
    def discount_factor(
        self, currency: str, date: datetime.date | str, *, collateral: str | None = None
    ) -> float:
        """The discount factor cash flows in `currency` under `collateral` read
        on `date`, as pricing reads it: a curve derived via a hub composed from
        its three sources, any other as pinned. `collateral` defaults to the
        currency's own. `curve()` refuses a derived curve, which holds none,
        naming this reader."""
    def repo_discount(self, key: str, date: datetime.date | str) -> float:
        """The discount factor a trade financed on `repo(KEY)` reads on `date`:
        a spread chain composed onto its base, `1/P = 1/P_base + Σ s·τ`, as
        pricing composes it; a whole repo curve as pinned."""
    def curve(self, id: str) -> DiscountCurve:
        """The curve pinned under `id`, with the ladder it was pinned with
        reattached — so a curve read out of one market and pinned into another
        still carries the par risk a ladder reads.

        `id` is the spelling `contents()` lists and a risk row prints, e.g.
        `discount(USD)` or `projection(USD-SOFR)`.

        Raises:

        `ValueError` for an unparseable id; `PricingError` naming the held keys
        for a curve this market does not hold. A `credit(...)` or
        `inflation(...)` id is refused naming the reader that serves it — those
        are different curve types and cross as different classes.
        """
    def credit_curve(self, reference: str) -> tuple[SurvivalCurve, float | None]:
        """The survival curve and stated recovery pinned under the credit
        identity `reference` — the spelling a `contents()` row under `reference`
        prints, which respells into this reader and into a scenario selector.

        The recovery comes back with the curve because it is the assumption the
        quote carries: a survival curve without it has unrecoverable units.

        Raises:
        `PricingError` naming the identity where the market pins no credit for
        it; `ValueError` for a spelling that is no identity, a bare entity
        included.
        """
    def inflation_curve(self, index: str) -> InflationCurve:
        """The inflation curve pinned under `index`.

        Raises:
        `PricingError` naming the index where the market pins no inflation curve.
        """
    def cms_spread_correlation(self, index: str, other: str) -> CmsSpreadCorrelationCurve:
        """The CMS spread correlation pinned for the swap indices `index` and
        `other`, in either order — the flat mark or the term structure.

        Raises:
        `PricingError` naming the pair where the market pins none.
        """
    def basket_correlation(self, key: str) -> float:
        """The basket correlation pinned under `key`.

        Raises:
        `PricingError` naming the key where the market pins none.
        """
    def recovery_floor(self, credit_index: str) -> float:
        """The recovery floor pinned for `credit_index`.

        Raises:
        `PricingError` naming the index where the market pins none.
        """
    def copula_dof(self, credit_index: str) -> tuple[float, float]:
        """The double-t degrees of freedom `(factor_dof, idiosyncratic_dof)`
        pinned for `credit_index`.

        Raises:
        `PricingError` naming the index where the market pins none.
        """
    def base_correlation(self, credit_index: str) -> BaseCorrelation:
        """The base correlation pinned under `credit_index`.

        Raises ``PricingError`` naming the index where the market pins none."""

    def fx_rate(self, base: str, quote: str) -> float:
        """The FX rate pinned for the pair, **as it was given**.

        Not a triangulated cross: a rate the market reaches only through a
        pivot is a valuation-time derivation, and a pinned ``EURUSD`` does not
        make ``USDEUR`` readable here. Raises ``MarketDataError`` on a miss."""

    def try_fx_rate(self, base: str, quote: str) -> float | None:
        """The spot pinned for `base`/`quote`, or `None` where the market pins
        no quote for the pair — `fx_rate` with absence as an ordinary answer."""
    def fx_settlement(self, base: str, quote: str) -> datetime.date | None:
        """The date the quote for the pair settles on: its spot date off the
        market's reference date, as the pin dated it. ``None`` where the
        market holds no quote for the pair."""

    def fx_rate_today(self, base: str, quote: str, *, collateral: str | None = None) -> float:
        """The rate the pair converts at today: the quote carried from its
        settlement date through each currency's discount curve under
        ``collateral`` where the market holds one, and its own curve
        otherwise — each currency's own where ``collateral`` is omitted. What
        a valuation converts a foreign value at, and what a book translates
        under a trade's collateral; ``fx_rate`` is the quote itself."""

    def fx_vols(self, base: str, quote: str) -> FxVolSurface:
        """The FX volatility surface pinned for the pair.

        Takes the pair because the store holds one surface per pair."""

    def swaption_vols(self, currency: str) -> RateVolSurface:
        """The swaption volatility surface pinned for `currency`.

        Raises:
        `PricingError` naming the currency where the market pins no surface.
        """
    def bond_yield_vols(self, key: str) -> RateVolSurface:
        """The bond-yield volatility surface pinned under `key`: a currency
        code, or the security an option names.

        Raises:
        `PricingError` naming the key where the market pins no surface.
        """
    def cap_vols(self, currency: str) -> RateVolSurface:
        """The cap volatility surface pinned for `currency`.

        Raises:
        `PricingError` naming the currency where the market pins no surface.
        """
    def cpi_vols(self, index: str) -> CpiVolSurface:
        """The zero-coupon CPI option vol surface pinned for the price index
        `index`.

        Raises:
        `PricingError` naming the index where the market pins no surface.
        """
    def yoy_vols(self, index: str) -> YoyVolSurface:
        """The year-on-year inflation optionlet vol surface pinned for the
        price index `index`.

        Raises:
        `PricingError` naming the index where the market pins no surface.
        """
    def credit_vols(self, reference: str) -> CreditVolSurface:
        """The credit volatility surface pinned under the credit identity
        `reference`.

        Raises:
        `PricingError` naming the identity where the market pins no surface.
        """
    def __eq__(self, other: object) -> bool: ...
    def __repr__(self) -> str: ...
    def with_counterparties(self, counterparties: list[Counterparty]) -> MarketContext:
        """This market carrying `counterparties` as the master a draft's
        counterparty is resolved from. Reference data, not a market input:
        it moves no value and two markets differing only here compare equal."""
    def try_counterparty(self, acronym: str) -> Counterparty | None:
        """The counterparty under `acronym`, or `None` on a market given no
        master or an acronym it does not hold."""
    def counterparty(self, acronym: str) -> Counterparty:
        """As `try_counterparty`, refusing where the market carries none: a
        `PricingError` naming the key and how to carry it."""
    def try_recipe(self, key: str) -> CurveRecipe | None:
        """How a curve under `key` would be built, as a `CurveRecipe` value, or
        `None` where this market carries no recipe for it.

        `key` is the collateral spelling a discount pin and a risk row use —
        `"USD"`, or `"EUR-CSA-USD"` for a cross-collateral key. A key naming no
        currency pair has no recipe, because the registry is keyed by pairs.
        """
    def recipe(self, key: str) -> CurveRecipe:
        """As `try_recipe`, refusing where the market carries none: a
        `PricingError` naming the key and how to carry it."""
    def with_fixings(
        self, observations: list[tuple[str | Index, datetime.date | str, float]]
    ) -> MarketContext:
        """Pins past fixings as `(index, date, value)` observations.

        They replace the prints pinned before; a print pinned again keeps what
        earlier dates knew of it, so pinning the full set each day leaves every
        earlier date as it was.

        The key is validated where it is published, exactly as `with_projection`
        validates its own — the two binders key the same namespace. A string
        must be a registered index code in its registered casing, or a
        well-formed FX key such as `"FX-EURUSD"` (FX fixings are a namespace no
        registry holds, so their keys are checked for shape); anything else
        raises naming the offending observation and the registered indices,
        because a fixing stored under a spelling no coupon carries is never
        read. An `Index` value publishes without a lookup, under the name a leg
        on that index would carry, and so does a string naming a curve this
        market already pins — an inflation key, or the code of a bespoke index
        bound as a value.
        """
    def with_fx_rates(
        self, quotes: Mapping[str, float] | list[tuple[str, str, float]]
    ) -> MarketContext:
        """Pins spot FX: `rate` units of `quote` per one `base`, as a mapping of
        pair to rate (``{"EUR/USD": 1.0850}``, the pair spelled as every
        reading prints it) or as a list of `(base, quote, rate)` quotes. A pair
        that does not parse, or a currency that is not one, raises
        ``ValueError``.
        """
    def vols(
        self, id: str
    ) -> (
        FxVolSurface
        | RateVolSurface
        | SabrVolSurface
        | CreditVolSurface
        | YoyVolSurface
        | CpiVolSurface
        | FutureOptionVolSurface
    ):
        """The volatility surface pinned under `id` — the `kind(key)` spelling
        a `contents()` row composes into, `swaption_vol(USD)` or
        `fx_vol(EUR/USD)` — as the class that kind is pinned as. One reader
        over every surface, as `curve(id)` is over every rate curve; each
        kind's own reader (`swaption_vols`, `fx_vols`, ...) reads the same
        store. A rate smile comes back as the grid or the SABR surface it was
        pinned as.

        Raises:
        `ValueError` for a spelling that names no surface;
        `MissingMarketInputError` naming the kind and key where the market
        pins none.
        """
    def with_vols(
        self,
        id: str,
        surface: FxVolSurface
        | RateVolSurface
        | SabrVolSurface
        | CreditVolSurface
        | YoyVolSurface
        | CpiVolSurface
        | FutureOptionVolSurface,
    ) -> MarketContext:
        """Pins `surface` under `id`, the `kind(key)` spelling `vols` reads and
        a `contents()` row composes into — so a surface read from one market
        pins into another under the row that listed it:
        ``other.with_vols(id, market.vols(id))``. Each kind's own binder
        (`with_swaption_vols`, `with_fx_vols`, ...) fills the same store.

        Raises:
        `ValueError` for a spelling that names no surface, or an FX surface on
        another pair than the id names; `TypeError` naming the class the kind
        takes where `surface` is another.
        """
    def with_fx_vols(self, surface: FxVolSurface) -> MarketContext:
        """Pins an FX volatility surface."""
    def with_swaption_vols(
        self, currency: str, surface: RateVolSurface | SabrVolSurface
    ) -> MarketContext:
        """Pins a currency's swaption volatility surface — a grid or a SABR
        smile — what a European swaption reads.
        """
    def with_bond_yield_vols(self, key: str, surface: RateVolSurface) -> MarketContext:
        """Pins a bond yield volatility surface under `key` — a currency code,
        or the security an option names: the same
        grid type, read at a forward modified duration on its second axis.
        """
    def with_cap_vols(
        self, currency: str, surface: RateVolSurface | SabrVolSurface
    ) -> MarketContext:
        """A currency's cap vol surface — a grid or a SABR smile — read at each
        caplet's fixing and the index tenor on its second axis."""
    def with_future_price(self, contract: str, price: float) -> MarketContext:
        """Pins the listed future `contract`'s quoted price (`"CBOT-ZN-2027-03"`),
        per 100 face — one lifted input on the futures-price axis."""
    def with_equity_spot(self, equity: str, price: float) -> MarketContext:
        """Pins the equity's quoted spot — one lifted input on the equity
        axis."""
    def equity_spot(self, equity: str) -> float:
        """The quoted spot of `equity`. Raises `MissingMarketInputError` naming
        the equity where no spot is pinned, as `fixing` and `fx_rate` raise;
        `try_equity_spot` hands back `None` instead."""
    def try_equity_spot(self, equity: str) -> float | None:
        """The quoted spot of `equity`, or `None` where the market pins none:
        absence as an ordinary answer, as `try_fixing` gives it."""
    def with_equity_vols(self, equity: str, surface: FutureOptionVolSurface) -> MarketContext:
        """Pins the equity's option vol surface — listed expiry × strike, what
        every option on the equity reads."""
    def equity_vols(self, equity: str) -> FutureOptionVolSurface:
        """The option vol surface pinned for the equity."""
    def future_price(self, contract: str) -> float:
        """The quoted price of the listed future `contract`, per 100. Raises
        `MissingMarketInputError` naming the contract where no price is
        pinned; `try_future_price` hands back `None` instead."""
    def try_future_price(self, contract: str) -> float | None:
        """The quoted price of the listed future `contract`, per 100, or `None`
        where the market pins none. A code that names no contract still raises
        ``ValueError``: that is a misspelling, not an absence."""
    def with_future_option_vols(
        self, contract: str, surface: FutureOptionVolSurface
    ) -> MarketContext:
        """Pins the listed future `contract`'s option vol surface — what every
        option exercising into it reads."""
    def future_option_vols(self, contract: str) -> FutureOptionVolSurface:
        """The option vol surface pinned for the listed future `contract`."""
    def with_cpi_vols(self, index: str, surface: CpiVolSurface) -> MarketContext:
        """Pins a price index's zero-coupon CPI option vol surface — what a
        zero-coupon inflation cap, floor or collared CPI notional on `index`
        reads."""
    def with_yoy_vols(self, index: str, surface: YoyVolSurface) -> MarketContext:
        """Pins a price index's year-on-year inflation optionlet vol surface —
        what a YoY cap, floor or collared YoY coupon on `index` reads."""
    def with_credit_vols(self, reference: str, surface: CreditVolSurface) -> MarketContext:
        """Pins `surface` as the credit vol surface for the credit identity
        `reference` — the identity its credit curve is under, a single name's or
        an index's — what a CDS option on it reads."""
    def with_credit_intensity(
        self,
        reference: str,
        currency: str,
        mean_reversion: float,
        vol: float,
        correlation: float,
    ) -> MarketContext:
        """Pins `reference`'s Gaussian intensity — its mean reversion, volatility
        and correlation with `currency`'s Hull–White factor — under the labels a
        correlated repack gap reads."""
    def with_fx_rate_correlation(
        self, base: str, quote: str, currency: str, correlation: float
    ) -> MarketContext:
        """Pins the correlation between the FX pair `base`/`quote` and
        `currency`'s Hull–White factor, read by a cross-currency repack
        simulation on the correlation axis."""
    def with_fx_credit_correlation(
        self, base: str, quote: str, reference: str, correlation: float
    ) -> MarketContext:
        """Pins the correlation between the FX pair `base`/`quote` and
        `reference`'s intensity."""
    def with_rate_correlation(self, currency: str, other: str, correlation: float) -> MarketContext:
        """Pins the correlation between two currencies' Hull–White factors."""
    def with_credit_crisis(
        self,
        reference: str,
        rate: float,
        jump_mean: float,
        default_probability: float,
    ) -> MarketContext:
        """Pins `reference`'s crises — their arrival rate, the mean spread jump
        each brings, and the probability one defaults the issuer at once — under
        the labels a simulated repack gap reads."""
    def with_hull_white(
        self,
        currency: str,
        mean_reversion: float,
        sigma: float | list[tuple[datetime.date | str, float]],
    ) -> MarketContext:
        """Pins the Hull–White mean reversion and volatility for `currency`'s rates:
        `sigma` a float, or `(date, σ)` pieces — each date its piece's interval
        end, the last extending flat. Pinning either spelling removes the other
        for the currency.
        """
    def with_pinned_input(self, label: str, value: float) -> MarketContext:
        """Pins an exogenous input under `label` — a number the market watches
        and risks on its own axis.
        """
    def with_flat_swaption_vol(
        self,
        currency: str,
        expiry: datetime.date | str,
        end: datetime.date | str,
        normal_vol: float,
    ) -> MarketContext:
        """Pin one ATM swaption normal vol. Named apart from
        :meth:`with_swaption_vols`, which pins a whole surface."""
    def discount(self, currency: str, *, collateral: str | None = None) -> DiscountCurve:
        """The discount curve pinned for `currency` under `collateral`, what
        `with_discount` took. Raises `PricingError` naming `discount(KEY)`
        where the market pins none."""
    def try_discount(self, currency: str, *, collateral: str | None = None) -> DiscountCurve | None:
        """The discount curve pinned for `currency` under `collateral`, or
        `None`."""
    def projection(self, index: str | Index) -> DiscountCurve:
        """The projection curve pinned for `index`, what `with_projection`
        took. Raises `PricingError` naming `projection(INDEX)` where the
        market pins none."""
    def try_projection(self, index: str | Index) -> DiscountCurve | None:
        """The projection curve pinned for `index`, or `None`."""
    def repo_curve(self, key: str) -> DiscountCurve:
        """The whole repo curve pinned under `key`, what `with_repo_curve`
        took; a key holding a spread is read with `repo_spread`. Raises
        `PricingError` naming `repo(KEY)` where the market pins none."""
    def try_repo_curve(self, key: str) -> DiscountCurve | None:
        """The whole repo curve pinned under `key`, or `None`."""
    def repo_spread(self, key: str) -> tuple[RepoSpreadCurve, str]:
        """The spread pinned under `repo(KEY)` and the key it sits over, as
        `(spread, over)`: what `with_repo_spread` took. Raises `PricingError`
        naming `repo(KEY)` where the market pins no spread under it."""
    def try_repo_spread(self, key: str) -> tuple[RepoSpreadCurve, str] | None:
        """The spread pinned under `repo(KEY)` and the key it sits over, or
        `None`."""
    def security_spread(self, key: str) -> SpreadCurve:
        """The security spread curve pinned under `key`, what
        `with_security_spread` took. Raises `PricingError` naming
        `security_spread(KEY)` where the market pins none."""
    def try_security_spread(self, key: str) -> SpreadCurve | None:
        """The security spread curve pinned under `key`, or `None`."""
    def try_pinned_input(self, label: str) -> float | None:
        """The value pinned under `label`, or `None` if the market carries none."""
    def pinned_input(self, label: str) -> float:
        """As `try_pinned_input`, refusing where the market carries none: a
        `PricingError` naming the key and how to carry it."""
    def try_hull_white(
        self, currency: str
    ) -> tuple[float, float | list[tuple[datetime.date, float]]] | None:
        """The Hull–White parameters pinned for `currency`, as
        `(mean_reversion, sigma)` — `sigma` a float, or the `(date, σ)` pieces
        by interval end — or `None` where the market pins none. The shape
        `with_hull_white` takes, so the pair pins back unchanged."""
    def hull_white(
        self, currency: str
    ) -> tuple[float, float | list[tuple[datetime.date, float]]]:
        """As `try_hull_white`, refusing where the market carries none: a
        `PricingError` naming the key and how to carry it."""
    def try_credit_intensity(self, reference: str, currency: str) -> tuple[float, float, float] | None:
        """The Gaussian intensity pinned for `reference` against `currency`'s
        Hull–White factor, as `(mean_reversion, vol, correlation)`, or `None`
        where the market pins none."""
    def credit_intensity(self, reference: str, currency: str) -> tuple[float, float, float]:
        """As `try_credit_intensity`, refusing where the market carries none: a
        `PricingError` naming the key and how to carry it."""
    def try_credit_crisis(self, reference: str) -> tuple[float, float, float] | None:
        """The crises pinned for `reference`, as `(rate, jump_mean,
        default_probability)`, or `None` where the market pins none."""
    def credit_crisis(self, reference: str) -> tuple[float, float, float]:
        """As `try_credit_crisis`, refusing where the market carries none: a
        `PricingError` naming the key and how to carry it."""
    def try_fx_rate_correlation(self, base: str, quote: str, currency: str) -> float | None:
        """The correlation pinned between the FX pair `base`/`quote` and
        `currency`'s Hull–White factor, or `None`."""
    def fx_rate_correlation(self, base: str, quote: str, currency: str) -> float:
        """As `try_fx_rate_correlation`, refusing where the market carries none: a
        `PricingError` naming the key and how to carry it."""
    def try_fx_credit_correlation(self, base: str, quote: str, reference: str) -> float | None:
        """The correlation pinned between the FX pair `base`/`quote` and
        `reference`'s intensity, or `None`."""
    def fx_credit_correlation(self, base: str, quote: str, reference: str) -> float:
        """As `try_fx_credit_correlation`, refusing where the market carries none: a
        `PricingError` naming the key and how to carry it."""
    def try_rate_correlation(self, currency: str, other: str) -> float | None:
        """The correlation pinned between two currencies' Hull–White factors,
        in either order, or `None`."""
    def rate_correlation(self, currency: str, other: str) -> float:
        """As `try_rate_correlation`, refusing where the market carries none: a
        `PricingError` naming the key and how to carry it."""
    def fx_rates(self) -> dict[str, float]:
        """Every pinned FX spot, as a mapping of pair to rate in the direction
        each was given (``{"EUR/USD": 1.0850}``) — the shape `with_fx_rates`
        takes, so the pair round-trips."""
    def counterparties(self) -> list[Counterparty]:
        """Every counterparty of the master this market carries, by acronym;
        empty on a market given none."""
    def has(self, kind: MarketKind | str, key: str) -> bool:
        """Whether this market holds the input `contents()` would list as
        `(kind, key)` — ``has("discount", "USD")``, ``has("fx", "EUR/USD")``,
        ``has("swaption_vol", "EUR")``. The question every `try_*` reader
        asks, for any input; a key `contents()` never prints is `False`. A
        kind that is not one `contents()` can print raises `ValueError`
        listing the kinds, so a misspelt kind is not mistaken for an absent
        input."""
    def under(self, scenario: Scenario) -> MarketContext:
        """This market under `scenario`: every admitted input wrapped in its
        family's shock, everything else carried through.

        A market like any other — value, risk, report and attribution all run
        against it, and it lifts to the base's parameter vector, so a risk
        vector taken under a scenario lines up with the base's row for row.
        The receiver is untouched.
        """

class Instrument:
    """A tradable instrument."""

    def with_exercise_decision(self, exercised: bool) -> Instrument:
        """Record a physical FX exercise or lapse on or after expiry."""
    def with_fx_barrier(
        self, *, action: BarrierAction | str, lower: float | None = None,
        upper: float | None = None, already_touched: bool = False,
    ) -> Instrument:
        """Continuous zero-rebate barrier. Supply one boundary or both, in quote per base."""
    def with_vanna_volga(self) -> Instrument:
        """Use the 25-delta put, ATM and 25-delta call for vanna-volga pricing."""
    def __copy__(self) -> Instrument: ...
    def __deepcopy__(self, memo: dict) -> Instrument: ...
    def product(self) -> ProductKind:
        """Which product this is, as a `ProductKind`."""
    def engine(self) -> SwaptionEngine | BondOptionEngine | None:
        """Which model prices this instrument, where it chooses one: a European
        swaption's `surface`/`hull_white`, a bond option's `yield_vol`/`hull_white`;
        `None` otherwise."""
    def underlying(self) -> Instrument | None:
        """The instrument an option is written on — a swaption's swap, a bond
        option's bond — or `None`."""
    def market_data_needs(self) -> list[tuple[str, str]]:
        """The market data this instrument needs, as identifiers only.

        A list of `(kind, key)` pairs of strings, the rows
        `MarketContext.contents()` lists once the market holds them — no
        numbers, because a declaration carries none. Pairs and not a mapping,
        because a kind can repeat: a product projecting off a basket of
        indices declares one `projection_basket` row per index, and a mapping
        would keep the last. `dict(needs)` is the reading for a product whose
        kinds are each declared once. Every value is the identifier's **canonical** spelling, the one
        the vocabulary parses back to the same identifier — never debug
        formatting, which nothing round-trips.
        """
    def fixings_needed(
        self, valuation: datetime.date | str
    ) -> list[tuple[str, datetime.date]]:
        """The published fixings a valuation on `valuation` will read, as
        `(index, date)` pairs.

        A query over the instrument's own resets, not a valuation: it takes no
        market, and the date decides only which resets are already past —
        those are the ones a fixings store must hold, and the only ones
        reported, because a reset still to come is projected off a curve.
        Every index spelling is the canonical store key, so a reported pair
        goes straight into `MarketContext.with_fixings` unretyped. An instrument with
        no floating reset reports an empty list.
        """
    def contract_dates(self) -> list[tuple[str, datetime.date]]:
        """The contract dates this instrument resolved to, as `(name, date)` pairs.

        These are exactly the dates a **stated** constructor takes, so a product
        built through the derived form can be read back and rebuilt through the
        stated one — which is what makes the two forms checkable against each
        other rather than merely both present.

        Empty for a product with no stated form: the listing names what a caller
        could state, not every date a product holds. `final_payment_date` remains
        the accessor for a calibration pillar.
        """
    def diagnostics(
        self, market: MarketContext, *, cds_config: IsdaCdsConfig | None = None
    ) -> (
        BondOptionDiagnostics
        | BondFutureOptionDiagnostics
        | FxOptionDiagnostics
        | CdsDiagnostics
        | CreditLinkedSwapDiagnostics
    ):
        """What this product's valuation resolved to on `market`: a bond option
        (yield-vol engine; the Hull-White engine has no such decomposition and
        raises), a bond future option, an FX option, a CDS or a credit-linked
        swap, each as its own diagnostics class. Any other product raises
        `ValueError` naming `diagnostics`."""
    def with_hull_white_convexity(self) -> Instrument:
        """This rate future with its convexity modelled under Hull-White on the
        market's parameters for its currency: a term contract by the Hull-White
        convexity bias, a compounded overnight one (SR3, SONIA) in arrears from
        its first unprinted day, an averaged one (SR1) print by print. Any other
        product raises `ValueError` naming it."""
    def final_payment_date(self) -> datetime.date | None:
        """The date of the instrument's final payment — the pillar a calibration
        calibration instrument on it belongs to — or `None` for a product no ladder is built
        from.
        """
    def latest_relevant_date(self) -> datetime.date | None:
        """The latest date the instrument reads: the latest of its payment dates
        and of its IBOR coupons' fixing-window ends. `None` for a
        product with no legs."""
    def legs(self) -> list[Leg] | None:
        """The instrument's legs, in the order it declares them, or `None` for a
        product that carries no coupon schedule.

        Each carries the discount key this instrument declares, so a leg taken
        out of an instrument values on the same curve it valued on inside it.
        Two legs the instrument declares that a caller sums therefore come to
        the instrument's own present value.

        A cross-currency swap's legs are on the sides the trade has them, each
        discounted on its own currency's collateral, so each values to its
        `leg_npvs` row in its own currency. A resetting leg comes back for its
        schedule and refuses to be valued: its notionals are forward FX.
        """
    def swaption_basket(self, market: MarketContext, *, method: BasketMethod | str = "naive") -> Records:
        """Co-terminal ATM or delta-gamma matched calibration swaptions."""
    def float_float_report(self, market: MarketContext, *, reprice: bool = False) -> Records:
        """Signed leg PV, BPS and fair spreads in input order. Use reprice for nonlinear coupons."""
    def bond_status(self, trade_date: datetime.date | str) -> Records:
        """Settlement, outstanding principal and adjacent payments on a trade date."""
    def bond_settlement(
        self, market: MarketContext, settlement: datetime.date | str, *,
        clean_price: float | None = None, yield_: float | None = None,
        yield_convention: YieldConvention | str = "Default", day_count: DayCountFraction | str | None = None,
    ) -> Records:
        """Bond clean price, dirty price and accrued per 100 outstanding."""
    def cms_bond_settlement(
        self, market: MarketContext, settlement: datetime.date | str, *,
        clean_price: float | None = None, yield_: float | None = None,
        yield_convention: YieldConvention | str = "Default", day_count: DayCountFraction | str | None = None,
    ) -> Records:
        """CMS bond clean price, dirty price and accrued per 100 outstanding."""
    def settlement_delta(self, down: MarketContext, up: MarketContext, step: float) -> float:
        """Central difference of settled PV per unit of a symmetric market shock."""
    def npv(self, market: MarketContext, currency: str | None = None, *, cds_config: IsdaCdsConfig | None = None) -> float:
        """The instrument's present value against `market`, in `npv_currency()`.

        The **passive** instantiation of the same seam a book values through —
        lift, view, resolve the declaration, price — with the interpreter lock
        released for the duration, as `Book.npv` releases it.
        """
    def optionlet_greeks(self, market: MarketContext) -> list[dict[str, float | str]]:
        """Unpaid optionlet price, delta, gamma and vega with ISO fixing, forward, weight and vol."""
    def grid_prices(
        self, market: MarketContext, intervals: list[int], *,
        exercise: list[datetime.date] | None = None, monitor: list[datetime.date] | None = None,
        reference: float | None = None,
    ) -> list[dict[str, float | int | bool | None]]:
        """Equity or exchange option premiums on increasing grids. Each row
        contains intervals, price, warning, signed error and observed order.
        Pass Bermudan exercise dates on a European vanilla or discrete monitoring
        dates on a barrier. Empty monitoring means continuous. Error and order
        need a signed reference premium. Undefined entries are None."""
    def implied_vol(
        self,
        market: MarketContext,
        premium: float | None = None,
        *,
        min_vol: float = 1e-7,
        max_vol: float = 4.0,
        accuracy: float = 1e-8,
        max_evaluations: int = 100,
    ) -> float:
        """The one flat volatility under which this option or straddle, priced
        at it, is worth `premium` — or, with none given, its own value against
        `market`. A European equity barrier (with configurable solver bounds), an FX option, a cap or floor, a surface-engine European swaption, or an FX or swaption straddle."""
    def npv_currency(self) -> str:
        """The currency `npv` is in: a cash-settled forward's (an NDF's)
        settlement currency, a physical one's quote currency, a cross-currency
        swap's quoted leg's whichever side is paid (a non-deliverable one's
        settlement currency)."""
    def leg_npvs(self, market: MarketContext, reporting_currency: str | None = None) -> Records:
        """A cross-currency swap's value by leg against `market`, pay leg
        first, with the columns ``side, ccy, npv_local, npv_ccy, npv, pnl_ccy,
        npv_pnl``: each leg in its own currency, in `npv_currency()` and in
        `reporting_currency` (default `npv_currency()`), converted at the market's spot, resets
        and exchanges included. Each value column sums to the swap's value in
        that currency. Raises for any other product."""
    def par_rate(self, market: MarketContext, *, cds_config: IsdaCdsConfig | None = None) -> float:
        """The par rate — the fixed rate, coupon or forward that values the
        instrument at zero.
        """
    def callable_fair_rate(self, market: MarketContext) -> Records:
        """Solve the callable swap's fixed coupon and cancellation strike together.
        Return one row with decimal rate, currency residual, slope per unit
        rate, lower and upper bracket endpoints and iteration count. Repricing
        must be within 1e-10 times notional. Regular roots support first-order
        implicit risk. Flat roots and inconsistent one-sided slopes at exercise
        switches raise SolveError. Use par_rate for just the rate. par_spread
        is unsupported because the cancellation spread rule is unspecified.
        """
    def exercise_probabilities(self, market: MarketContext, *, steps: int | None = None) -> Records:
        """When a Bermudan swaption, or a callable swap's cancellation right, is
        first exercised, one row per exercise date. Probabilities are
        undiscounted, under the model's risk-neutral measure, and
        first_exercise_probability sums with never_exercised_probability to one.
        conditional_probability is nan where nothing survives or no decision is
        open. digital_value is the present value of one unit paid on first
        exercise. exercised_by is the deciding side. steps is the total number
        of lattice steps, by default the grid the price uses.
        """
    def exercise_boundaries(self, market: MarketContext, *, steps: int | None = None) -> Records:
        """The decimal short rates at which a Bermudan swaption, or a callable
        swap's cancellation right, is exercised, one row per date and interval.
        region is none, all, above, below, between or disconnected. A bound is
        nan where the interval runs off the lattice. Bounds are exercising
        nodes, within one rate_step of the critical rate.
        """
    def par_spread(self, market: MarketContext, *, cds_config: IsdaCdsConfig | None = None) -> float:
        """The par spread — the margin over the floating side that values the
        instrument at zero, where the product defines one.
        """
    def cashflow_records(self, market: MarketContext) -> Records:
        """The instrument's cashflow schedule against `market`, as named parallel
        columns.

        One row per coupon, over the instrument's legs in the order it declares
        them. It takes a **market**, not a curve: the projected rate, the
        pay-date discount factor and the present value are priced quantities,
        and which curve fills which role is the market's to resolve. The same
        lift-view-resolve seam `npv` walks, with the interpreter lock released
        for the duration.

        A product carrying no leg raises rather than returning an empty table,
        which would be indistinguishable from a schedule whose coupons have all
        paid.

        Every row names its ``leg`` (its leg's position in that order) and the
        ``index`` it resets on (empty where it resets on none). A FRA, which
        carries no leg, reports its one settlement as a ``Settlement`` row on
        the accrual start, worth its ``npv``. A zero-coupon inflation swap
        reports its two payments at maturity, ``Fixed`` then ``Indexed``, whose
        ``pv`` sums to its ``npv``.

        A non-deliverable swap's rows keep their own currency's ``amount``, and
        fill ``settlement_currency`` and ``fx_fixing_date``; their
        ``discount_factor`` is the FX conversion and the discount in one factor,
        so ``pv`` is in the settlement currency and sums to ``npv``.
        """

class AccrualCompounding:
    """How an overnight leg accumulates its prints over a period: ``Simple``
    (the market's *averaged* leg), ``Compounded`` or ``Continuous``. Every
    ``accrual_compounding`` parameter takes the member or its string."""

    Simple: AccrualCompounding
    Compounded: AccrualCompounding
    Continuous: AccrualCompounding

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["AccrualCompounding"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "AccrualCompounding":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class OvernightSpreadCompounding:
    """Apply a spread once per overnight coupon or inside each daily factor."""

    Simple: OvernightSpreadCompounding
    Daily: OvernightSpreadCompounding

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["OvernightSpreadCompounding"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "OvernightSpreadCompounding":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class ResetCompounding:
    """How a multi-reset coupon combines its resets into one payment: the ISDA
    2006 methods ``Straight``, ``Flat`` and ``SpreadExclusive``, or
    ``Averaged``. The ``compounding`` of ``multi_reset_coupon`` takes the member
    or its string."""

    Straight: ResetCompounding
    Flat: ResetCompounding
    SpreadExclusive: ResetCompounding
    Averaged: ResetCompounding

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["ResetCompounding"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "ResetCompounding":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class Direction:
    """Which side of a leg the holder is on: ``Receive`` or ``Pay``. Every
    ``direction`` parameter takes the member or its string (``"pay"``,
    ``"payer"``, ``"short"``)."""

    Receive: Direction
    Pay: Direction

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["Direction"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "Direction":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class AnyCoupon:
    """One coupon of the core's closed set.

    Opaque — there is no constructor. A coupon is built by one of the coupon
    constructors in ``helixio.legs``, such as :func:`fixed_rate_coupon`,
    :func:`ibor_coupon`, :func:`overnight_coupon` or :func:`redemption`, which
    is where the set stays closed.
    """

    def __eq__(self, other: object) -> bool:
        """Structural equality: the same coupon shape with the same terms."""
    def kind(self) -> str:
        """Which kind of coupon this is: the `kind` column's spelling."""
    def payment_date(self) -> datetime.date:
        """The payment date."""
    def accrual_start(self) -> datetime.date | None:
        """Accrual start, or `None` for a coupon that accrues over nothing."""
    def accrual_end(self) -> datetime.date | None:
        """Accrual end, or `None` for a coupon that accrues over nothing."""
    def fixing_date(self) -> datetime.date | None:
        """The reset date, for a coupon that has one."""
    def notional(self) -> float:
        """The notional the coupon accrues on.

        Zero for a redemption, which accrues on nothing. Its *amount* is
        `amount`.
        """
    def amount(self) -> float | None:
        """The amount this flow pays where the contract fixes it: a
        redemption's stated amount, or a fixed coupon's notional times rate
        times year fraction. `None` when the rate must be projected."""

    def year_fraction(self) -> float:
        """The accrual year fraction under the coupon's own day count."""
    def day_count(self) -> DayCountFraction | None:
        """The basis the coupon accrues on, or `None` for one that accrues over
        nothing — the code the core's own vocabulary round-trips.
        """
    def currency(self) -> str:
        """The currency the coupon pays in."""
    def contract_rate(self) -> float | None:
        """The rate written into the contract, for a coupon that carries one — a
        fixed rate, never a projection.
        """

class Leg:
    """A compiled leg: coupons in payment order, valued on its own.

    A leg's floating coupons may name any number of distinct indices. The leg
    declares the first two, in first-seen order, as its `projection` and
    `second_projection`, and any further ones in its `projection_basket`, so a
    market missing one refuses the valuation naming it. Each coupon is priced
    off the curve its own index names — a stub read off a second tenor, or a
    basis leg beside its base, is one leg."""

    def __eq__(self, other: object) -> bool:
        """Structural equality: the same coupons on the same side, accumulating
        alike, discounted on the same key."""
    def __init__(
        self,
        coupons: list[AnyCoupon],
        direction: Direction | str = "receive",
        discount: str = "USD",
    ) -> None: ...
    def coupons(self) -> list[AnyCoupon]:
        """The coupons, in payment order."""
    def with_ratchet(self, previous: float, max_up: float, max_down: float) -> Leg:
        """Limit a single floating reset relative to the previous paid rate."""
    def with_collar(self, cap: float | None = None, floor: float | None = None) -> Leg:
        """This leg with every IBOR, overnight and CMS coupon's rate capped at
        `cap` and floored at `floor`; other coupons are unchanged. A collared
        IBOR or overnight coupon still to fix is valued with its options off
        the currency's cap vol surface, a CMS one off the swaption smile, which
        the leg then declares; a printed reset pays its rate clamped."""
    def with_digital(
        self,
        call: tuple[float, float | None, bool] | None = None,
        put: tuple[float, float | None, bool] | None = None,
        naked: bool = False,
        gap: float = 1e-4,
    ) -> Leg:
        """This leg with digital options on every IBOR, overnight and CMS
        coupon's rate; other coupons are unchanged. `call` and
        `put` are each `(strike, payoff, long)`: a cash-or-nothing rate or
        `None` for asset-or-nothing. The coupon pays its own rate as well
        unless `naked`; a digital still to fix is a call spread `gap` wide off
        the currency's cap vol surface."""
    def direction(self) -> Direction:
        """The side this leg is on."""
    def accumulation(self) -> str:
        """How this leg's coupons combine into what it is worth: `"per_coupon"`
        for a leg whose coupons each pay on their own date, or the zero-coupon
        rule the leg accumulates under.
        """
    def pays(self) -> datetime.date | None:
        """The single date a zero-coupon leg pays on, or `None` where each coupon
        pays on its own.
        """
    def currency(self) -> str | None:
        """The currency the leg pays in, or `None` for an empty leg."""
    def market_data_needs(self) -> list[tuple[str, str]]:
        """The market data this leg needs, as identifier pairs in the shape an
        instrument reports: `discount`, then `projection` and
        `second_projection` for the indices its coupons name, in first-seen
        order."""
    def with_cms_fixing(self, *, in_arrears: bool = False, fixing_days: int | None = None) -> Leg:
        """Observe CMS at period start or end, less a business-day fixing lag."""
    def group_resets(self, resets_per_coupon: int, *, compounding: ResetCompounding | str = "spread_exclusive") -> Leg:
        """Group IBOR reset dates into payments, keeping each final reset's payment date."""
    def overnight_rates(self, market: MarketContext) -> Records:
        """Unpaid overnight rates, effective spreads and settlement rates in decimals."""
    def npv(self, market: MarketContext) -> float:
        """The leg's present value against `market`.

        The same lift-view-resolve seam an instrument's `npv` walks, resolving
        the declaration this leg makes rather than one an instrument makes for
        it, with the interpreter lock released for the duration.
        """
    def bps(self, market: MarketContext) -> float:
        """This leg's basis-point sensitivity against `market`: one basis point
        of every accruing coupon's rate, discounted. A redemption adds nothing; a paid leg's BPS is
        negative."""
    def bps_by_flow(self, market: MarketContext) -> list[float]:
        """`bps` flow by flow: one figure per `cashflow_records` row, in its
        order, each flow's one basis point on its own. A redemption
        gives zero; the figures sum to `bps`."""
    def cashflow_records(self, market: MarketContext) -> Records:
        """This leg's cashflow schedule against `market`, as named parallel
        columns — the same table, with the same columns in the same order, that
        `Instrument.cashflow_records` produces for the instrument holding it,
        except ``leg``: a leg on its own is its table's only leg, numbered 0.
        """
    def __len__(self) -> int: ...

def accumulated_fixed_leg(
    currency: str,
    effective: datetime.date | str,
    maturity: datetime.date | str,
    *,
    notional: float,
    fixed_rate: float,
    day_count: DayCountFraction | str,
    accrual_compounding: AccrualCompounding | str = "compounded",
    direction: Direction | str = "receive",
    discount: str = "USD",
    frequency: Frequency | Period | str | None = None,
) -> Leg:
    """The **fixed side of a zero-coupon swap**: one coupon carrying `fixed_rate`
    over `[effective, maturity]`, accruing under `accrual_compounding` into a single
    payment at maturity.

    It is a leg of one coupon because what makes it zero-coupon is how the leg
    accumulates, not what the coupon is. `accrual_compounding` is the core's own
    vocabulary: `"Compounded"` gives `(1 + K)^τ`, `"Simple"` gives `1 + K·τ`,
    and the two are different money. With `frequency`, `τ` is measured period
    by period on that frequency and summed, so `"1/1"` counts one per
    sub-period, as FpML's `1/1` does per calculation period: five annual years
    compound `(1 + K)^5`.
    """
def accumulated_float_leg(
    coupons: list[AnyCoupon],
    pays: datetime.date | str,
    direction: Direction | str = "receive",
    discount: str = "USD",
) -> Leg:
    """The **floating side of a zero-coupon swap**: `coupons`' rates compounding
    period by period into a single payment at `pays`.

    The coupons are ordinary ones — the same an IBOR leg carries. What makes the
    side zero-coupon is that they accumulate rather than each paying on its own
    date, which is why the same strip can be built either way and is worth
    different money.
    """
def cpi_coupon(
    currency: str,
    accrual_start: datetime.date | str,
    accrual_end: datetime.date | str,
    payment_date: datetime.date | str,
    *,
    notional: float,
    fixed_rate: float,
    day_count: DayCountFraction | str,
    index: str,
    base_index: float,
    lag_months: int | None = None,
) -> AnyCoupon:
    """One CPI coupon: `notional × fixed_rate × accrual fraction × I(end)/base_index`,
    accruing from `accrual_start` to `accrual_end` under `day_count` and paid
    on `payment_date` in `currency`.

    `index` is a registered price index; its level is observed for the accrual
    end `lag_months` back (the index's own lag when `None`) under its own
    interpolation, a published print first and the inflation curve otherwise.
    `base_index` is the contract's base level. A leg holding CPI coupons
    declares the index as its inflation curve."""

def cpi_redemption(
    currency: str,
    payment_date: datetime.date | str,
    *,
    notional: float,
    index: str,
    base_index: float,
    observation: datetime.date | str | None = None,
    lag_months: int | None = None,
    growth_only: bool = True,
    base_date: datetime.date | str | None = None,
) -> AnyCoupon:
    """A CPI leg's indexed notional paid on `payment_date`: `notional ×
    (I/base_index − 1)` where only the growth is paid (the default) or `notional × I/base_index`, `I` the index
    observed for `observation` (the payment date when `None`) `lag_months`
    back (the index's own lag when `None`) under its own interpolation.
    `base_date` is the date the base level stands for: a collar on the
    notional (`Leg.with_collar`) is struck in annualised zero-coupon rates
    from it, so a floor at 0 is a linker's deflation floor."""

def cpi_coupons(
    schedule: Schedule,
    payment_dates: list[datetime.date | str],
    currency: str,
    *,
    notional: float,
    fixed_rate: float,
    day_count: DayCountFraction | str,
    index: str,
    base_index: float,
    lag_months: int | None = None,
) -> list[AnyCoupon]:
    """A CPI coupon strip over `schedule`, one coupon per calculation period:
    `cpi_coupon` per period, computing nothing it does not."""

def cpi_leg(
    schedule: Schedule,
    payment_dates: list[datetime.date | str],
    currency: str,
    *,
    notional: float,
    fixed_rate: float,
    day_count: DayCountFraction | str,
    index: str,
    base_index: float,
    lag_months: int | None = None,
    direction: Direction | str = "receive",
    discount: str | None = None,
) -> Leg:
    """A CPI leg: the coupons `cpi_coupons` builds, compiled into a
    `Leg` on `direction` and discounted on `discount`.

    Every argument before `direction` is `cpi_coupons`'s own. `direction`
    is `"receive"` or `"pay"`; `discount` is the discount key the leg is valued
    under — a currency code for cash collateral in that currency, or a named
    curve — and defaults to the currency the coupons pay in. The result goes
    straight where a product takes a leg."""

def fixed_rate_coupons(
    schedule: Schedule,
    payment_dates: list[datetime.date | str],
    currency: str,
    *,
    notional: float | list[float],
    fixed_rate: float | list[float],
    day_count: DayCountFraction | str,
) -> list[AnyCoupon]:
    """A fixed-rate coupon strip over `schedule`, one coupon per calculation period.

    The edge that makes `Schedule` load-bearing: a schedule reaches a valued leg
    with no date written down by the caller in between. Composes
    `fixed_rate_coupon` and computes nothing it does not.

    ``notional`` is one float for every period, or a list of one per period in
    schedule order: an amortising strip. A list
    of another length, or a value that isn't finite, raises ``ValueError``.
    """

def fixed_rate_leg(
    schedule: Schedule,
    payment_dates: list[datetime.date | str],
    currency: str,
    *,
    notional: float | list[float],
    fixed_rate: float | list[float],
    day_count: DayCountFraction | str,
    direction: Direction | str = "receive",
    discount: str | None = None,
) -> Leg:
    """A fixed-rate leg: the coupons `fixed_rate_coupons` builds, compiled into a
    `Leg` on `direction` and discounted on `discount`.

    Every argument before `direction` is `fixed_rate_coupons`'s own. `direction`
    is `"receive"` or `"pay"`; `discount` is the discount key the leg is valued
    under — a currency code for cash collateral in that currency, or a named
    curve — and defaults to the currency the coupons pay in. The result goes
    straight where a product takes a leg."""

def range_accrual_coupon(
    currency: str,
    accrual_start: datetime.date | str,
    accrual_end: datetime.date | str,
    payment_date: datetime.date | str,
    *,
    notional: float,
    fixed_rate: float,
    day_count: DayCountFraction | str,
    index: str,
    lower: float | None = None,
    upper: float | None = None,
    gap: float = 0.0001,
) -> AnyCoupon:
    """One range accrual: `notional × fixed_rate × accrual fraction × (days in
    range) / (days)`, every calendar day from `accrual_start` to `accrual_end`
    observing the fixing of `index` (a registered term index) on the latest
    business day on or before it, in range when it lies in `[lower, upper]` (a
    bound left `None` is open).

    A day still to fix is in range with the probability two digitals give,
    each a call spread `gap` wide off the currency's cap vol surface, which a
    leg holding the coupon declares; a fixed day reads its print."""

def cms_coupon(
    template: str | Template,
    tenor: Period | str,
    accrual_start: datetime.date | str,
    accrual_end: datetime.date | str,
    payment_date: datetime.date | str,
    *,
    notional: float,
    day_count: DayCountFraction | str,
    gearing: float = 1.0,
    spread: float = 0.0,
    mean_reversion: float = 0.01,
) -> AnyCoupon:
    """A CMS coupon on the swap index `template` at `tenor`, fixing in advance
    and convexity-adjusted by linear TSR; a leg holding it declares the
    currency's swaption vols."""
def yoy_inflation_coupon(
    currency: str,
    accrual_start: datetime.date | str,
    accrual_end: datetime.date | str,
    payment_date: datetime.date | str,
    *,
    notional: float,
    day_count: DayCountFraction | str,
    index: str,
    gearing: float = 1.0,
    spread: float = 0.0,
    lag_months: int | None = None,
) -> AnyCoupon:
    """One year-on-year inflation coupon: `notional × accrual fraction ×
    (gearing × (I(end)/I(start) − 1) + spread)`. Cap, floor or digitise it
    with `Leg.with_collar` / `Leg.with_digital`: each option is a YoY
    optionlet off the index's YoY vol surface."""
def yoy_inflation_coupons(
    schedule: Schedule,
    payment_dates: list[datetime.date | str],
    currency: str,
    *,
    notional: float,
    day_count: DayCountFraction | str,
    index: str,
    gearing: float = 1.0,
    spread: float = 0.0,
    lag_months: int | None = None,
) -> list[AnyCoupon]:
    """A year-on-year inflation coupon strip over `schedule`, one coupon per
    calculation period."""

def yoy_inflation_leg(
    schedule: Schedule,
    payment_dates: list[datetime.date | str],
    currency: str,
    *,
    notional: float,
    day_count: DayCountFraction | str,
    index: str,
    gearing: float = 1.0,
    spread: float = 0.0,
    lag_months: int | None = None,
    direction: Direction | str = "receive",
    discount: str | None = None,
) -> Leg:
    """A year-on-year inflation leg: the coupons `yoy_inflation_coupons` builds, compiled into a
    `Leg` on `direction` and discounted on `discount`.

    Every argument before `direction` is `yoy_inflation_coupons`'s own. `direction`
    is `"receive"` or `"pay"`; `discount` is the discount key the leg is valued
    under — a currency code for cash collateral in that currency, or a named
    curve — and defaults to the currency the coupons pay in. The result goes
    straight where a product takes a leg."""

def cms_coupons(
    schedule: Schedule,
    payment_dates: list[datetime.date | str],
    template: str | Template,
    tenor: Period | str,
    *,
    notional: float | list[float],
    day_count: DayCountFraction | str,
    gearing: float | list[float] = 1.0,
    spread: float | list[float] = 0.0,
    mean_reversion: float = 0.01,
) -> list[AnyCoupon]:
    """A CMS coupon strip over `schedule`, one coupon per calculation period."""

def cms_leg(
    schedule: Schedule,
    payment_dates: list[datetime.date | str],
    template: str | Template,
    tenor: Period | str,
    *,
    notional: float | list[float],
    day_count: DayCountFraction | str,
    gearing: float | list[float] = 1.0,
    spread: float | list[float] = 0.0,
    mean_reversion: float = 0.01,
    direction: Direction | str = "receive",
    discount: str | None = None,
) -> Leg:
    """A CMS leg: the coupons `cms_coupons` builds, compiled into a
    `Leg` on `direction` and discounted on `discount`.

    Every argument before `direction` is `cms_coupons`'s own. `direction`
    is `"receive"` or `"pay"`; `discount` is the discount key the leg is valued
    under — a currency code for cash collateral in that currency, or a named
    curve — and defaults to the currency the coupons pay in. The result goes
    straight where a product takes a leg."""

def cms_spread_coupon(
    template: str | Template,
    tenor: Period | str,
    minus_tenor: Period | str,
    accrual_start: datetime.date | str,
    accrual_end: datetime.date | str,
    payment_date: datetime.date | str,
    *,
    notional: float,
    day_count: DayCountFraction | str,
    correlation: float | str,
    gearing: float = 1.0,
    spread: float = 0.0,
    mean_reversion: float = 0.01,
) -> AnyCoupon:
    """A CMS spread coupon, `CMS(tenor) − CMS(minus_tenor)` on `template`, the
    two rates joined by `correlation`: a number, the contract's, with no risk
    row, or `"Market"`, the market's mark for the pair of swap indices
    (`MarketContext.with_cms_spread_correlation`), with one."""
def cms_spread_coupons(
    schedule: Schedule,
    payment_dates: list[datetime.date | str],
    template: str | Template,
    tenor: Period | str,
    minus_tenor: Period | str,
    *,
    notional: float,
    day_count: DayCountFraction | str,
    correlation: float | str,
    gearing: float = 1.0,
    spread: float = 0.0,
    mean_reversion: float = 0.01,
) -> list[AnyCoupon]:
    """A CMS spread coupon strip over `schedule`, one coupon per calculation period."""

def cms_spread_leg(
    schedule: Schedule,
    payment_dates: list[datetime.date | str],
    template: str | Template,
    tenor: Period | str,
    minus_tenor: Period | str,
    *,
    notional: float,
    day_count: DayCountFraction | str,
    correlation: float | str,
    gearing: float = 1.0,
    spread: float = 0.0,
    mean_reversion: float = 0.01,
    direction: Direction | str = "receive",
    discount: str | None = None,
) -> Leg:
    """A CMS-spread leg: the coupons `cms_spread_coupons` builds, compiled into a
    `Leg` on `direction` and discounted on `discount`.

    Every argument before `direction` is `cms_spread_coupons`'s own. `direction`
    is `"receive"` or `"pay"`; `discount` is the discount key the leg is valued
    under — a currency code for cash collateral in that currency, or a named
    curve — and defaults to the currency the coupons pay in. The result goes
    straight where a product takes a leg."""

def range_accrual_coupons(
    schedule: Schedule,
    payment_dates: list[datetime.date | str],
    currency: str,
    *,
    notional: float,
    fixed_rate: float,
    day_count: DayCountFraction | str,
    index: str,
    lower: float | None = None,
    upper: float | None = None,
    gap: float = 0.0001,
) -> list[AnyCoupon]:
    """A range accrual strip over `schedule`, one coupon per calculation period:
    `range_accrual_coupon` per period, computing nothing it does not."""

def range_accrual_leg(
    schedule: Schedule,
    payment_dates: list[datetime.date | str],
    currency: str,
    *,
    notional: float,
    fixed_rate: float,
    day_count: DayCountFraction | str,
    index: str,
    lower: float | None = None,
    upper: float | None = None,
    gap: float = 0.0001,
    direction: Direction | str = "receive",
    discount: str | None = None,
) -> Leg:
    """A range-accrual leg: the coupons `range_accrual_coupons` builds, compiled into a
    `Leg` on `direction` and discounted on `discount`.

    Every argument before `direction` is `range_accrual_coupons`'s own. `direction`
    is `"receive"` or `"pay"`; `discount` is the discount key the leg is valued
    under — a currency code for cash collateral in that currency, or a named
    curve — and defaults to the currency the coupons pay in. The result goes
    straight where a product takes a leg."""

def ibor_coupons(
    schedule: Schedule,
    payment_dates: list[datetime.date | str],
    currency: str,
    *,
    notional: float | list[float],
    index: str,
    day_count: DayCountFraction | str,
    gearing: float | list[float] = 1.0,
    spread: float | list[float] = 0.0,
    stub_rate: StubRule | str | tuple[str, str] = "own_accrual",
    projection: IborProjection | str = "index_tenor",
) -> list[AnyCoupon]:
    """An IBOR coupon strip over `schedule`, one coupon per calculation period.

    On a registered term index each coupon is the one Rust's
    `ibor_leg_on_index` builds: it fixes on the index's own lag before its
    accrual start (EURIBOR two TARGET days), and a regular period projects over
    the index's own window, a stub over its accrual. On a name the registry
    does not hold, a coupon fixes on its accrual start and projects over its
    accrual.

    `stub_rate=` elects how a stub reads the index: `"own_accrual"` (the default,
    projecting over its own accrual), `"index_tenor"` (the index's full
    Designated Maturity), or a `(shorter, longer)` pair of registered term
    indices electing ISDA 2006 §8.3 Linear Interpolation.

    ``projection`` is the window every coupon forwards over: ``"index_tenor"``
    (the default) or ``"accrual_period"`` (``"par"``), each coupon's own accrual
    period, fixing on the same date: a par coupon.
    An elected ``stub_rate`` beside ``"accrual_period"`` raises ``ValueError``.

    ``notional`` is one float for every period, or a list of one per period in
    schedule order: an amortising strip. A list
    of another length, or a value that isn't finite, raises ``ValueError``.
    """

def ibor_leg(
    schedule: Schedule,
    payment_dates: list[datetime.date | str],
    currency: str,
    *,
    notional: float | list[float],
    index: str,
    day_count: DayCountFraction | str,
    gearing: float | list[float] = 1.0,
    spread: float | list[float] = 0.0,
    stub_rate: StubRule | str | tuple[str, str] = "own_accrual",
    projection: IborProjection | str = "index_tenor",
    direction: Direction | str = "receive",
    discount: str | None = None,
) -> Leg:
    """An IBOR leg: the coupons `ibor_coupons` builds, compiled into a
    `Leg` on `direction` and discounted on `discount`.

    Every argument before `direction` is `ibor_coupons`'s own. `direction`
    is `"receive"` or `"pay"`; `discount` is the discount key the leg is valued
    under — a currency code for cash collateral in that currency, or a named
    curve — and defaults to the currency the coupons pay in. The result goes
    straight where a product takes a leg."""

def overnight_coupons(
    schedule: Schedule,
    payment_dates: list[datetime.date | str],
    currency: str,
    *,
    notional: float | list[float],
    index: str,
    day_count: DayCountFraction | str,
    calendar: str,
    index_day_count: DayCountFraction | str,
    accrual_compounding: AccrualCompounding | str = "compounded",
    gearing: float = 1.0,
    spread: float = 0.0,
    lookback: int = 0,
    observation_shift: int = 0,
    lockout: int = 0,
    observation_cap: float | None = None,
    observation_floor: float | None = None,
    spread_compounding: OvernightSpreadCompounding | str = "simple",
    rounding_precision: int | None = None,
) -> list[AnyCoupon]:
    """An overnight coupon strip over `schedule`, one coupon per calculation period.

    `lookback`, `observation_shift`, `lockout`, `observation_cap` and
    `observation_floor` are the observation conventions `overnight_coupon`
    takes, applied to every period.

    ``notional`` is one float for every period, or a list of one per period in
    schedule order: an amortising strip. A list
    of another length, or a value that isn't finite, raises ``ValueError``.
    `spread_compounding="daily"` includes margin in each growth factor.
    `rounding_precision` rounds only the payment rate (0 to 16 decimal places).
    """

def overnight_leg(
    schedule: Schedule,
    payment_dates: list[datetime.date | str],
    currency: str,
    *,
    notional: float | list[float],
    index: str,
    day_count: DayCountFraction | str,
    calendar: str,
    index_day_count: DayCountFraction | str,
    accrual_compounding: AccrualCompounding | str = "compounded",
    gearing: float = 1.0,
    spread: float = 0.0,
    lookback: int = 0,
    observation_shift: int = 0,
    lockout: int = 0,
    observation_cap: float | None = None,
    observation_floor: float | None = None,
    spread_compounding: OvernightSpreadCompounding | str = "simple",
    rounding_precision: int | None = None,
    direction: Direction | str = "receive",
    discount: str | None = None,
) -> Leg:
    """An overnight leg: the coupons `overnight_coupons` builds, compiled into a
    `Leg` on `direction` and discounted on `discount`.

    Every argument before `direction` is `overnight_coupons`'s own. `direction`
    is `"receive"` or `"pay"`; `discount` is the discount key the leg is valued
    under — a currency code for cash collateral in that currency, or a named
    curve — and defaults to the currency the coupons pay in. The result goes
    straight where a product takes a leg."""

def fixed_rate_coupon(
    currency: str,
    accrual_start: datetime.date | str,
    accrual_end: datetime.date | str,
    payment_date: datetime.date | str,
    *,
    notional: float,
    fixed_rate: float,
    day_count: DayCountFraction | str,
) -> AnyCoupon:
    """One fixed-rate coupon: `notional × fixed_rate × accrual fraction`, accruing
    from `accrual_start` to `accrual_end` under `day_count` and paid on
    `payment_date` in `currency`.
    """
def ibor_coupon(
    currency: str,
    accrual_start: datetime.date | str,
    accrual_end: datetime.date | str,
    payment_date: datetime.date | str,
    *,
    notional: float,
    index: str,
    day_count: DayCountFraction | str,
    gearing: float = 1.0,
    spread: float = 0.0,
    fixing_date: datetime.date | str | None = None,
    fixing_window: tuple[datetime.date | str, datetime.date | str] | FixingWindowRule | str | None = None,
) -> AnyCoupon:
    """An IBOR-style coupon: one fixing of `index` per period, geared and spread.

    `fixing_date` of `None` leaves the period always projected. The coupon holds
    which index it references and when it resets — never what the index printed,
    which is a market observation with its own risk axis.

    `fixing_window` is the `(start, end)` the index's own rate spans, where that
    is not the accrual period: a coupon whose accrual boundary is a holiday on
    the index's calendar fixes on the index's value dates, not on the boundary.
    The forward is read between those dates over the registered index's own
    day count, and the amount still accrues over the accrual period. `None`
    projects over the accrual period. `"value_dates"` takes the window from the
    index: its value date for each boundary, the fixing two index business days
    back carried two forward.
    `"index_tenor"` spans the index's own tenor instead: from the accrual
    start's value date to that date's maturity. A window needs a registered IBOR index, because only one
    says what day count its rate is quoted on.
    """
def overnight_coupon(
    currency: str,
    accrual_start: datetime.date | str,
    accrual_end: datetime.date | str,
    payment_date: datetime.date | str,
    *,
    notional: float,
    index: str,
    day_count: DayCountFraction | str,
    calendar: str,
    index_day_count: DayCountFraction | str,
    accrual_compounding: AccrualCompounding | str = "compounded",
    gearing: float = 1.0,
    spread: float = 0.0,
    lookback: int = 0,
    observation_shift: int = 0,
    lockout: int = 0,
    observation_cap: float | None = None,
    observation_floor: float | None = None,
    spread_compounding: OvernightSpreadCompounding | str = "simple",
    rounding_precision: int | None = None,
) -> AnyCoupon:
    """A compounded overnight coupon on `index`, observed over `calendar`.

    The daily strip is built by the same function an overnight leg builds its
    own with — one observation per business day, each spanning to the next and
    capped at the accrual end — so a coupon composed here observes exactly what
    the same period inside a swap observes. `accrual_compounding` is the core's own
    vocabulary: `"Compounded"` is the SOFR and ESTR convention, `"Simple"` (or
    `"averaged"`) the Fed Funds one, and `"Continuous"` is refused by the core,
    because no market accrues an overnight leg that way.

    `lookback`, `observation_shift` and `lockout` are the RFR observation
    conventions in business days of `calendar`: each interest day reads the
    rate `lookback` days earlier on its own weight; the whole observation
    period moves `observation_shift` days earlier, weighted on its own days;
    the last `lockout` days repeat the rate of the first of them.
    `observation_cap` and `observation_floor` bound each daily rate, as
    decimals. The defaults are the plain strip with no bounds.
    `spread_compounding="daily"` includes margin in each growth factor.
    `rounding_precision` rounds only the payment rate (0 to 16 decimal places).
    """
def multi_reset_coupon(
    currency: str,
    accrual_start: datetime.date | str,
    accrual_end: datetime.date | str,
    payment_date: datetime.date | str,
    *,
    notional: float,
    index: str,
    day_count: DayCountFraction | str,
    reset_tenor: Period | str,
    compounding: ResetCompounding | str = "straight",
    gearing: float = 1.0,
    spread: float = 0.0,
    stub_rate: StubRule | str | tuple[str, str] = "index_tenor",
) -> AnyCoupon:
    """A multi-reset coupon: `index` resets every `reset_tenor` over the accrual
    and the resets combine into one payment under `compounding` — `"straight"`,
    `"flat"`, `"spread_exclusive"` (the ISDA 2006 methods) or `"averaged"`.

    A final sub-period the reset tenor leaves short reads the index as `stub_rate`
    says: `"index_tenor"` (its full Designated Maturity),
    `"own_accrual"` (projected over the sub-period itself), or a
    `(shorter, longer)` pair of registered term indices blended by ISDA 2006
    §8.3 Linear Interpolation.
    """
def multi_reset_coupons(
    schedule: Schedule,
    payment_dates: list[datetime.date | str],
    currency: str,
    *,
    notional: float,
    index: str,
    day_count: DayCountFraction | str,
    reset_tenor: Period | str,
    compounding: ResetCompounding | str = "straight",
    gearing: float = 1.0,
    spread: float = 0.0,
    stub_rate: StubRule | str | tuple[str, str] = "index_tenor",
) -> list[AnyCoupon]:
    """A multi-reset coupon strip over `schedule`, one coupon per calculation
    period, each resetting every `reset_tenor` and each final short
    sub-period reading the index as `stub_rate` says (see `multi_reset_coupon`).
    """

def multi_reset_leg(
    schedule: Schedule,
    payment_dates: list[datetime.date | str],
    currency: str,
    *,
    notional: float,
    index: str,
    day_count: DayCountFraction | str,
    reset_tenor: Period | str,
    compounding: ResetCompounding | str = "straight",
    gearing: float = 1.0,
    spread: float = 0.0,
    stub_rate: StubRule | str | tuple[str, str] = "index_tenor",
    direction: Direction | str = "receive",
    discount: str | None = None,
) -> Leg:
    """A multi-reset leg: the coupons `multi_reset_coupons` builds, compiled into a
    `Leg` on `direction` and discounted on `discount`.

    Every argument before `direction` is `multi_reset_coupons`'s own. `direction`
    is `"receive"` or `"pay"`; `discount` is the discount key the leg is valued
    under — a currency code for cash collateral in that currency, or a named
    curve — and defaults to the currency the coupons pay in. The result goes
    straight where a product takes a leg."""

def redemption(
    currency: str,
    payment_date: datetime.date | str,
    *,
    amount: float,
) -> AnyCoupon:
    """A dated payment of a known amount — a redemption, a fee, a notional
    exchange. It accrues over nothing and pays no rate.
    """

class ShiftType:
    """Whether a scenario leg moves its inputs relatively, `x·(1 + s)`, or
    absolutely, `x + s`. Unset, each input keeps its own
    convention: curves absolute, FX spots and vols relative. ``Scenario``'s
    builders take the member or its string."""

    Relative: ShiftType
    Absolute: ShiftType

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["ShiftType"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "ShiftType":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class Axis:
    """What a sensitivity is to: the risk axes a report and a frame read. Every
    axis parameter takes the member or its string (``"rate"``,
    ``"security_spread"``); a member is not its string."""

    Rate: Axis
    Credit: Axis
    Fx: Axis
    Inflation: Axis
    SecuritySpread: Axis
    Repo: Axis
    FxVol: Axis
    RateVol: Axis
    Correlation: Axis
    Recovery: Axis
    CreditVol: Axis
    InflationVol: Axis
    FuturePrice: Axis
    Equity: Axis
    EquityVol: Axis

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["Axis"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "Axis":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class Basis:
    """Whose quote a sensitivity is expressed against: the curve nodes' own
    (``Zero``) or the calibrating instruments' (``Par``)."""

    Zero: Basis
    Par: Basis

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["Basis"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "Basis":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class Aggregation:
    """How a sensitivity is collapsed for reporting: one row (``Total``), a row
    per tenor bucket, per curve (``ByCurve``), or per contribution (``Ladder``).
    ``Bucketed`` reports on the tenors the curves at risk were quoted at."""

    Total: Aggregation
    Bucketed: Aggregation
    ByCurve: Aggregation
    Ladder: Aggregation

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["Aggregation"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "Aggregation":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class Scale:
    """The unit a sensitivity is reported in: ``Scale.Unit`` (per unit move of
    the quote), ``Scale.Bp``, ``Scale.Percent``, ``Scale.VolPoint``, or
    ``Scale.custom(factor)``. Spelled ``unit``, ``bp``, ``pct``, ``volpt`` or
    ``x<factor>``."""

    Unit: Scale
    Bp: Scale
    Percent: Scale
    VolPoint: Scale

    def __init__(self, spelling: str) -> None: ...
    @staticmethod
    def custom(factor: float) -> Scale:
        """Per `factor` of the quote, for any other multiple."""
    def factor(self) -> float:
        """The multiplier a per-unit reading is taken by."""
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The spelling the grammar and every `scale=` argument take."""
    @staticmethod
    def members() -> list["Scale"]:
        """Every named member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "Scale":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""
    def __eq__(self, other: object) -> bool: ...
    def __hash__(self) -> int: ...

class Measure:
    """A quantity a report asks for: ``Measure.Npv``, or a first-order
    sensitivity on an axis against a basis, collapsed by an aggregation, in a
    scale — what the grammar spells ``delta:<axis>[:<basis>[:<aggregation>]][:<scale>]``.

    A value beside the string, never instead of it: ``code()`` and ``str``
    print the grammar, ``Measure(spelling)`` parses it, ``delta(...)`` builds
    one from typed parts, and ``Book.report`` takes either. Equal and hashable
    by value; ``repr`` reads back."""

    Npv: Measure

    def __init__(self, spelling: str) -> None: ...
    @staticmethod
    def members() -> list["Measure"]:
        """Every named member: `Npv`. A sensitivity is built by `delta`."""
    @staticmethod
    def parse(spelling: str) -> "Measure":
        """The measure a grammar spelling names, or `ValueError`."""
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The grammar spelling, as a report row prints it."""
    def axis(self) -> Axis | None:
        """The axis, or `None` for `Npv`."""
    def basis(self) -> Basis | None:
        """The basis, or `None` for `Npv`."""
    def aggregation(self) -> Aggregation | None:
        """The aggregation, or `None` for `Npv`."""
    def scale(self) -> Scale | None:
        """The scale the measure states, or `None` where it states none — a
        value, or a delta left to the book's and the preset's defaults.
        """

class Selector:
    """What a scenario leg moves, as a typed value: built from named parts so
    an editor completes it and a misspelt part is refused where it is written,
    before any scenario runs. Every method that takes a selector takes this or
    its spelling, and ``code()`` is the spelling ``parse`` reads back."""

    @staticmethod
    def parse(spelling: str) -> Selector:
        """The selector `spelling` names — any selector a scenario takes as a
        string, including the ones with no constructor here. Anything else
        raises ``ValueError`` listing the accepted shapes."""
    @staticmethod
    def axis(axis: Axis | str) -> Selector:
        """Every input on one risk axis: ``Selector.axis("rate")``."""
    @staticmethod
    def discount(key: str) -> Selector:
        """The discount curve under collateral `key`: ``discount(USD)``."""
    @staticmethod
    def projection(index: str) -> Selector:
        """The projection curve of `index`: ``projection(USD-SOFR)``."""
    @staticmethod
    def credit(reference: str) -> Selector:
        """The survival curve of the credit `reference`."""
    @staticmethod
    def inflation(index: str) -> Selector:
        """The inflation curve of the price `index`."""
    @staticmethod
    def repo(key: str) -> Selector:
        """The repo curve under `key`."""
    @staticmethod
    def security_spread(key: str) -> Selector:
        """The security spread curve under `key`."""
    @staticmethod
    def fx(base: str, quote: str) -> Selector:
        """The quoted FX spot of `base`/`quote`, in the direction written."""
    @staticmethod
    def fx_vol(base: str, quote: str) -> Selector:
        """The vol surface of the pair `base`/`quote`."""
    @staticmethod
    def fx_risk_reversal(base: str, quote: str) -> Selector:
        """The risk reversal of the pair's smile, moved in vol points."""
    @staticmethod
    def fx_butterfly(base: str, quote: str) -> Selector:
        """The butterfly of the pair's smile, moved in vol points."""
    @staticmethod
    def rate_quotes(curve: Selector | str) -> Selector:
        """The par quotes a rate curve was calibrated from, the curve solved
        again from them: ``Selector.rate_quotes(Selector.discount("USD"))``.
        `curve` is a discount or projection selector, or its spelling."""
    @staticmethod
    def credit_quotes(reference: str) -> Selector:
        """The CDS quotes the survival curve of `reference` was calibrated
        from, the curve solved again from them."""
    @staticmethod
    def future_price(contract: str) -> Selector:
        """The quoted price of the listed future `contract`."""
    def code(self) -> str:
        """The selector's spelling, which ``parse`` reads back to the same
        value and every selector argument takes in its place."""
    def __eq__(self, other: object) -> bool: ...
    def __repr__(self) -> str: ...

class Scenario:
    """A named perturbation of the market, in the units its quotes are made in."""

    def __init__(self, label: str) -> None: ...
    @staticmethod
    def parallel(label: str, shift: float) -> Scenario:
        """Every rate curve's zero rate moved by `shift`, reported under `label`.

        Discount and projection curves both: the scenario
        ``Scenario(label).shift("rate", shift)``.
        """
    def shift(
        self, selector: Selector | str, amount: float, *, shift_type: ShiftType | str | None = None
    ) -> Scenario:
        """This scenario with `amount` added to every quote `selector` admits —
        a ``Selector`` or its spelling:
        an axis name (`"rate"`, `"credit"`), a curve (`"projection(USD-SOFR)"`),
        a surface, an FX smile's shape (`"fx_rr(EUR/USD)"`, `"fx_bf(EUR/USD)"`,
        moved in vol points), or a CMS spread correlation
        (`"cms_spread_correlation(EUR-EURIBOR-6M-IRS-10Y/EUR-EURIBOR-6M-IRS-2Y)"`,
        moved absolutely), or an entity's CDS quotes (`"credit_quotes(ACME)"`:
        the par spreads — or upfronts — its calibrated survival curve was
        solved from, moved absolutely by default and the curve solved again in
        its family; a curve pinned with no ladder raises `ValueError`, a ladder
        that no longer solves `CalibrationError`), or a rate curve's par quotes
        (`"rate_quotes(discount(USD))"`, `"rate_quotes(projection(USD-SOFR))"`:
        the par rates, basis spreads, futures rates or prices its calibrated
        curve was bootstrapped from, moved absolutely by default and the curve
        solved again in the form it was solved in, under every role it is
        pinned under; a bare, fitted or jointly solved curve raises
        `ValueError`, a ladder that no longer solves `CalibrationError`). `shift_type` (`"relative"` or `"absolute"`) asks
        for the other move
        where an input has one — a vol in vol points; unset, each input keeps
        its own convention.
        """
    def slope(
        self,
        selector: Selector | str,
        level: float,
        per_year: float,
        pivot_years: float,
        *,
        shift_type: ShiftType | str | None = None,
    ) -> Scenario:
        """This scenario with a slope leg: `level + per_year·(τ − pivot_years)`,
        τ in years from the curve's own reference date — or, for a vol or a
        CMS spread correlation term structure, the node's expiry in years
        Act/365F (a flat correlation mark takes a parallel shift only).
        """
    def bucket(
        self,
        selector: Selector | str,
        start: datetime.date | str,
        end: datetime.date | str,
        amount: float,
        *,
        shift_type: ShiftType | str | None = None,
    ) -> Scenario:
        """This scenario with a bucket leg: `amount` at the pillars — or, for a
        vol or a CMS spread correlation term structure, the expiries — between
        `start` and `end`, and nothing outside them.
        """
    def tent(
        self,
        selector: Selector | str,
        peak: datetime.date | str,
        amount: float,
        *,
        left: datetime.date | str | None = None,
        right: datetime.date | str | None = None,
        shift_type: ShiftType | str | None = None,
    ) -> Scenario:
        """This scenario with a tent leg: `amount` at `peak`, falling linearly to
        nothing at `left` and at `right`; a missing corner holds `amount` flat
        on its side. One bucket of a triangular sensitivity ladder."""
    def holding_outrights(self) -> Scenario:
        """This scenario moving FX-implied curves' spots with every FX leg and
        holding their outrights, so an FX shock's P&L is the one the AD FX delta
        predicts. By default the implied curves' rates are held instead."""
    def label(self) -> str:
        """What a report keys this scenario's row by."""
    def __len__(self) -> int: ...

class Lens:
    """A selection over a book: what a trade is, never what it is worth."""

    @staticmethod
    def all() -> Lens:
        """Every trade."""
    @staticmethod
    def currency(currency: str) -> Lens:
        """Trades in one currency."""
    @staticmethod
    def product(name: ProductKind | str) -> Lens:
        """Trades of one product, by its `ProductKind` or the product's name."""
    @staticmethod
    def id_prefix(prefix: str) -> Lens:
        """Trades whose identifier starts with `prefix`."""
    def and_(self, other: Lens) -> Lens:
        """This lens and `other`."""
    def or_(self, other: Lens) -> Lens:
        """This lens or `other`."""
    def __and__(self, other: Lens) -> Lens:
        """`a & b`: this lens and `other`, as `and_`."""
    def __or__(self, other: Lens) -> Lens:
        """`a | b`: this lens or `other`, as `or_`."""
    def excluding(self) -> Lens:
        """The complement of this lens."""
    def __invert__(self) -> Lens:
        """`~a`: the complement of this lens, as `excluding`."""

class Demand:
    """What a book needs from outside to price on a market, as
    `MarketContext.demand` derives it — or `MarketContext.demand_of` states it
    from explicit keys — and a source's `fetch` reads it."""

    def asks(self) -> bool:
        """Whether this demand asks a source for any strip, fixing, spot,
        equity spot or future price."""
    @property
    def as_of(self) -> datetime.date:
        """The date the market is as of."""
    @property
    def reporting(self) -> str | None:
        """The currency the book reports in, where it has one."""
    @property
    def keys(self) -> list[str]:
        """The collateral keys the snapshot builds, in build order."""
    @property
    def strips(self) -> Records:
        """`key` and `template`, one row a quote strip."""
    @property
    def fixings(self) -> Records:
        """`series` and `date`, one row a print a valuation reads."""
    @property
    def fx(self) -> list[str]:
        """The spots, each in its conventional quotation (`EUR/USD`)."""
    @property
    def unresolved(self) -> Records:
        """`curve` and `reason`, one row a curve no recipe builds."""
    @property
    def out_of_scope(self) -> list[str]:
        """What the book declares that sources do not serve yet."""
    @property
    def equity_spots(self) -> list[str]:
        """The equities whose quoted spot the market lacks, by name."""
    @property
    def future_prices(self) -> list[str]:
        """The listed futures whose quoted price the market lacks, each as its
        contract code (`CBOT-ZN-2027-03`)."""
    @property
    def bond_quotes(self) -> list[str]:
        """The securities whose quote the market lacks, each by its canonical
        identifier: one for every security spread a trade reads that the
        market does not pin, where it holds a security under that key."""
    @property
    def credit(self) -> list[str]:
        """The credit curves the book reads that the market does not hold, each
        by its full identity: `ENTITY/SENIORITY/DOCCLAUSE/CCY` for a single
        name, `FAMILY.SERIESvVERSION` for an index. `MarketData` takes each
        spelling back unchanged. The discount curve of each one's currency is
        demanded with it, among `keys` and `strips`."""
    @property
    def fx_vols(self) -> list[str]:
        """The FX vol surfaces the book reads that the market does not hold, each
        by the pair its FX vol template states (`EUR/USD`). `MarketData`
        answers each with the numbers the market quotes, by tenor and quote
        name; the template gives them their dates and conventions."""
    def recipe_ask(self) -> RecipeAsk:
        """The keys a recipe source is asked about."""
    def __repr__(self) -> str: ...

class RecipeAsk:
    """What a recipe source is asked about: the date and the collateral keys.

    `keys` lists only the keys the trades declare. A key built from other keys
    (a currency under foreign collateral, built from both currencies' own
    curves) needs their recipes too, and the ask does not name them: a source
    returns the recipes its answer depends on along with the ones asked for. A
    recipe for a key not asked about is accepted and used like any other."""

    @property
    def as_of(self) -> datetime.date:
        """The date the market is as of."""
    @property
    def keys(self) -> list[str]:
        """The collateral keys the book's trades declare."""
    def __repr__(self) -> str: ...

class SecurityAsk:
    """What a security source is asked about: identifiers, and whether their
    quotes are wanted with them. The reference data has no date."""

    @property
    def ids(self) -> list[str]:
        """The identifiers asked for, in the order named, each once."""
    @property
    def quotes_as_of(self) -> datetime.date | None:
        """The date quotes are wanted at — the market's own — or `None` where
        only reference data is asked for."""
    @property
    def names_as_of(self) -> datetime.date | None:
        """The date a name that moves is read at — the market's own, whether
        or not quotes are wanted — or `None` on an undated market. A
        government benchmark is another bond a year on: this says which
        day's. It dates which security a name means, never the reference
        data."""
    def __repr__(self) -> str: ...

class SecurityAnswer:
    """What a security source answers when it serves quotes with its reference
    data: `securities`, a mapping of each identifier exactly as asked to its
    `bonds.BondSpec`, and `bond_quotes`, a list of `(id, observed, value,
    measure)` at the ask's `quotes_as_of`. A source with no prices returns
    the plain mapping instead."""

    def __init__(
        self,
        securities: dict[str, BondSpec],
        bond_quotes: list[tuple[str, datetime.date | str, float, str]] = ...,
    ) -> None: ...
    @property
    def securities(self) -> dict[str, BondSpec]:
        """The specifications, by the identifier each answers as it was asked."""
    @property
    def bond_quotes(self) -> Records:
        """`id`, `observed`, `value`, `measure`."""
    def __repr__(self) -> str: ...

class BondSpec:
    """A fixed-coupon bond's reference data stated as data: its identifier,
    its aliases and its terms, with no market price. Validated as the bond
    builder validates it, where it is converted with `to_bond`.

    `first_coupon` states a first coupon more than a period after issue, and
    `penultimate_coupon` the last regular coupon before a short or long final
    period; `to_bond` refuses either beside a `schedule`.

    `calls` states issuer calls as `(date, clean_price)` pairs, ascending and
    strictly between issue and maturity. They are data: `to_bond()` is still
    the bullet to maturity, and only a bond's call yields read them.

    A term stated as a record is a dict keyed by field name: `ex_div` is
    `{"days", "day_type"}`, `accrual_roll` is `{"convention", "calendar"}`,
    `linker` is `{"index", "base_index", "lag_months",
    "index_interpolation", "redemption_floor"}`. An unknown key or a missing one raises `ValueError`
    naming it, and each reader returns the record the constructor takes.

    `switch` states a fixed-to-floating bond's switch as `{"date", "index",
    "margin"}`: the date its fixed coupon ends, callable at par, and the floating
    index and margin after it. The bond is read to the switch: `to_bond()` is
    the fixed bullet to the switch date, and `maturity` stays the real one. An
    index the rate-index registry does not hold raises `ValueError` naming it.

    `coupon_steps` states a step-up (or step-down) coupon as `(date, rate)`
    pairs, ascending and strictly between issue and maturity: the bond pays
    `coupon` until the first date, and each rate from its date on. A period
    accrues at the rate in force when it starts.

    `sinking` states a sinking fund as `(date, amount)` pairs, ascending, each
    on a coupon date before maturity: `amount` per 100 of the original face is
    repaid at par on `date`, and the rest at maturity. The bond amortises, and
    a bond handle's prices are per 100 of the face alive at settlement."""

    def __init__(
        self,
        identifier: str,
        currency: str,
        issue: datetime.date | str,
        maturity: datetime.date | str,
        *,
        coupon: float,
        frequency: Frequency | str,
        day_count: DayCountFraction | str,
        face: float = 100.0,
        aliases: list[str] = ...,
        settlement_days: int = 0,
        end_of_month: bool = False,
        ex_div: Mapping[str, Any] | None = None,
        calc_method: int | None = None,
        schedule: list[datetime.date | str] | None = None,
        yield_convention: YieldConvention | str | None = None,
        seniority: Seniority | str | None = None,
        repo_group: str | None = None,
        credit_entity: str | None = None,
        coupon_step_days: int | None = None,
        ex_div_dates: list[tuple[datetime.date | str, datetime.date | str]] | None = None,
        pays_in_kind: bool = False,
        first_coupon: datetime.date | str | None = None,
        penultimate_coupon: datetime.date | str | None = None,
        calls: list[tuple[datetime.date | str, float]] | None = None,
        switch: Mapping[str, Any] | None = None,
        coupon_steps: list[tuple[datetime.date | str, float]] | None = None,
        sinking: list[tuple[datetime.date | str, float]] | None = None,
        accrual_roll: Mapping[str, Any] | None = None,
        linker: Mapping[str, Any] | None = None,
    ) -> None: ...
    @staticmethod
    def of(identifier: str, bond: FixedRateBond, aliases: list[str] = ...) -> BondSpec:
        """The specification stating `bond` under `identifier` — the inverse of
        `to_bond`. A bond carrying a term a specification cannot state raises
        `ValueError` naming `identifier`. A notional profile is stated as a
        sinking fund."""
    def to_bond(self) -> FixedRateBond:
        """The bond this specification describes; terms the bond builder
        refuses raise `ValueError` naming the specification's identifier."""
    @property
    def identifier(self) -> str:
        """The canonical identifier."""
    @property
    def aliases(self) -> list[str]:
        """The other identifiers the security is known by."""
    @property
    def currency(self) -> str:
        """The currency code."""
    @property
    def coupon(self) -> float:
        """The annual coupon rate, as a decimal."""
    @property
    def frequency(self) -> Frequency:
        """The coupon frequency."""
    @property
    def day_count(self) -> DayCountFraction:
        """The accrual day count."""
    @property
    def face(self) -> float:
        """The redeemed par."""
    @property
    def issue(self) -> datetime.date:
        """The first accrual date."""
    @property
    def maturity(self) -> datetime.date:
        """The maturity date."""
    @property
    def first_coupon(self) -> datetime.date | None:
        """The date of an irregular first coupon, where the specification
        states one."""
    @property
    def penultimate_coupon(self) -> datetime.date | None:
        """The date of the last regular coupon before an irregular final
        period, where the specification states one."""
    @property
    def calls(self) -> list[tuple[datetime.date, float]]:
        """The issuer calls at a fixed clean price, as `(date, clean_price)`
        pairs in date order; empty for a bullet."""
    @property
    def linker(self) -> dict[str, Any] | None:
        """The indexation of an inflation-linked bond, as the record the
        constructor takes — `index`, `base_index`, `lag_months`,
        `index_interpolation`, `redemption_floor` — or `None` for a nominal bond."""
    def to_linker(self) -> Instrument:
        """The inflation-linked bond this specification describes, its real
        twin being what `to_bond` returns."""
    @property
    def accrual_roll(self) -> dict[str, str] | None:
        """How the coupon dates roll off non-business days, as the record the
        constructor takes — `convention`, `calendar` — or `None` where the
        specification states no roll (its calculation method may still imply
        one)."""
    @property
    def switch(self) -> dict[str, Any] | None:
        """The switch to floating, as the record the constructor takes —
        `date`, `index`, `margin` — or `None` for a fixed bond to maturity."""
    @property
    def coupon_steps(self) -> list[tuple[datetime.date, float]]:
        """The coupon steps, as `(date, rate)` pairs in date order; empty for a
        bond paying one coupon for its whole life."""
    @property
    def sinking(self) -> list[tuple[datetime.date, float]]:
        """The sinking fund, as `(date, amount)` pairs in date order, each amount
        per 100 of the original face; empty for a bond redeemed whole at
        maturity."""
    def __eq__(self, other: object) -> bool: ...
    def __repr__(self) -> str: ...

class MarketData:
    """What a source answered: strips as `(template, observed, [(locator,
    value), ...])`, a rate-future pillar optionally `(locator, price,
    convexity)` with its convexity adjustment as a decimal rate, fixings as `(series, date, value)`, spots as `(pair,
    observed, rate)`, equity spots as `(name, observed, price)`, listed-future
    prices as `(contract, observed, price)`, bond quotes as `(id, observed,
    value, measure)`, the measure `"clean"`, `"dirty"`, `"yield"` or
    `"spread"`, and credit ladders as `(identity, observed, recovery, coupon,
    [(tenor, quote, kind), ...])`.

    A credit ladder is one credit curve: the identity as a demand's `credit`
    spells it, the recovery the quotes assume, and one quote for each tenor
    the source chooses, in increasing order. A quote's kind is `"spread"` (a
    par spread, as a decimal), `"quoted"` (a quoted, or conventional, spread
    as a decimal: the flat spread the market quotes the standard contract at,
    converted to that contract's upfront at the ladder's coupon) or
    `"upfront"` (a fraction of notional, positive where the protection buyer
    pays). `coupon` is the running coupon the upfronts and quoted spreads are
    quoted against, as a decimal; it may be `None` only for a ladder of par
    spreads.

    FX vol quotes are `(pair, observed, [(tenor, quote, value), ...])`, one per
    surface: the pair as a demand's `fx_vols` spells it, and each number the
    market quotes under its tenor (`"3M"`) and quote name (`"ATM"`, `"25RR"`,
    `"25BF"`, `"10RR"`, `"10BF"`), as a decimal vol.

    Every list defaults to empty. Anything a demand names and this does not
    carry is a gap."""

    def __init__(
        self,
        strips: list[
            tuple[
                str,
                datetime.date | str,
                list[tuple[str | datetime.date, float] | tuple[str | datetime.date, float, float]],
            ]
        ] = ...,
        fixings: list[tuple[str, datetime.date | str, float]] = ...,
        fx: list[tuple[str, datetime.date | str, float]] = ...,
        equity_spots: list[tuple[str, datetime.date | str, float]] = ...,
        future_prices: list[tuple[str, datetime.date | str, float]] = ...,
        bond_quotes: list[tuple[str, datetime.date | str, float, str]] = ...,
        credit: list[
            tuple[str, datetime.date | str, float, float | None, list[tuple[str, float, str]]]
        ] = ...,
        fx_vols: list[tuple[str, datetime.date | str, list[tuple[Period | str, str, float]]]] = ...,
    ) -> None: ...
    @property
    def fx_vols(self) -> Records:
        """`pair`, `tenor`, `quote`, `value`, `observed` — one row a quote."""
    @property
    def credit(self) -> Records:
        """`credit`, `tenor`, `quote`, `kind`, `recovery`, `coupon`,
        `observed` — one row a tenor. `coupon` is NaN on a ladder that states
        none."""
    @property
    def bond_quotes(self) -> Records:
        """`id`, `observed`, `value`, `measure`."""
    @property
    def equity_spots(self) -> Records:
        """`name`, `observed`, `price`."""
    @property
    def future_prices(self) -> Records:
        """`contract`, `observed`, `price`."""
    @property
    def strips(self) -> Records:
        """`template`, `observed`, `locator`, `value`, `convexity` — one row a
        pillar. `convexity` is the adjustment a rate future was answered with,
        NaN on a pillar that states none."""
    @property
    def fixings(self) -> Records:
        """`series`, `date`, `value`."""
    @property
    def fx(self) -> Records:
        """`pair`, `observed`, `rate`."""
    def __repr__(self) -> str: ...

class CalendarSpec:
    """A calendar stated as data for `dates.ingest_calendars`: the code it
    binds, its holidays, and its weekend (Saturday and Sunday by default)."""

    def __init__(
        self, code: str, holidays: list[datetime.date | str], weekend: list[DayOfWeek | str] | None = None
    ) -> None: ...
    @property
    def code(self) -> str:
        """The code the calendar binds."""
    @property
    def holidays(self) -> list[datetime.date]:
        """The holidays it closes."""
    def __repr__(self) -> str: ...

class RecipeSpec:
    """A curve recipe stated as data, validated as the recipe builder
    validates it: discount segments as `(role, template)`, per projection index
    `"telescoping"` or its own strip's template, windows as `(template, start,
    end)`, and `overlap` — `"trim"` (the default), `"refuse"` or `"allow"` —
    for a sheet whose segments overlap. Any other `overlap` spelling raises
    `ValueError`."""

    def __init__(
        self,
        key: str,
        currency: str,
        discount: list[tuple[Role | str, str]] = ...,
        projection: dict[str, str] | None = None,
        windows: list[tuple[str, datetime.date | str, datetime.date | str]] = ...,
        via: str | None = None,
        overlap: Overlap | str = "trim",
    ) -> None: ...
    @staticmethod
    def of(key: str, recipe: CurveRecipe) -> RecipeSpec:
        """The spec stating `recipe` under `key` — the inverse of `to_recipe`."""
    def to_recipe(self) -> CurveRecipe:
        """The recipe this spec states; a refused template raises `ValueError`
        naming the spec's key."""
    @property
    def key(self) -> str:
        """The collateral key."""
    @property
    def overlap(self) -> Overlap:
        """What binding a sheet does where the segments overlap: `"trim"`,
        `"refuse"` or `"allow"`."""
    def __repr__(self) -> str: ...

class Counterparty:
    """A trading counterparty: its acronym and the CSA governing its trades.
    The CSA is named by its overnight index code (`"EUR-ESTR"`), as
    `with_csa` accepts one; a code naming no overnight index
    raises `ValueError`. A draft facing it (`ProductBuilder.with_counterparty`)
    discounts under the CSA: a USD trade under a EUR CSA on `USD-CSA-EUR`."""

    def __init__(self, acronym: str, csa: str) -> None: ...
    @property
    def acronym(self) -> str:
        """The counterparty's short identifier."""
    @property
    def csa(self) -> str:
        """The CSA's overnight index code."""
    def collateral_currency(self) -> str:
        """The currency the CSA posts collateral in."""
    def collateral_for(self, currency: str) -> str:
        """The discount key a trade in `currency` facing this counterparty
        declares: the currency itself where it is the CSA's, `"<ccy>-CSA-<csa>"`
        otherwise."""
    def __repr__(self) -> str: ...

class Trade(NamedTuple):
    """One position in a book: the `id` it is booked under, the `instrument`
    traded and the `quantity` of it, negative for a sold position. A tuple of
    the three in that order, read by name or unpacked."""

    id: str
    instrument: Instrument
    quantity: float
    @property
    def lifecycle(self) -> TradeLifecycle:
        """Dated financing events on this booking."""

class TradeLifecycle:
    """History and position snapshots for one trade."""
    @property
    def original_quantity(self) -> float:
        """Signed quantity before any unwinds."""
    def unwind(
        self, *, effective_date: datetime.date | str, settlement_date: datetime.date | str,
        settlement_usd: float, cost_basis_usd: float, notional: float | None = None,
    ) -> Trade:
        """Return a new trade with the unwind recorded. Omit notional to close all."""
    def unwind_at_market(self, market: MarketContext, *, cost_basis_usd: float, notional: float | None = None, settlement_date: datetime.date | str | None = None) -> Trade:
        """Close all or part at its USD mark carried to settlement."""
    def extend_repo(self, end: datetime.date | str) -> Trade:
        """Extend a term repo, preserving scheduled interim payments."""
    def reprice_repo(self, *, rate: float | None = None, spread: float | None = None) -> Trade:
        """Restate a whole repo at a new fixed rate or floating spread."""
    def roll_repo(self, end: datetime.date | str, *, rate: float | None = None, spread: float | None = None) -> Trade:
        """Start a new term at the previous end with the remaining quantity."""
    def reset_trs(self, effective_date: datetime.date | str, prices: list[float], *, fx_rate: float | None = None, haircut: float | None = None, funding_notional: float | None = None, funding_margin: float | None = None) -> Trade:
        """Start a successor at a scheduled reset after settling prior cash."""
    def at(self, *, as_of: datetime.date | str) -> Trade | None:
        """Position at close, or None once fully unwound."""
    def events(self, *, as_of: datetime.date | str) -> Records:
        """Effective events, settlement cash and realized P&L in USD.

        Lifecycle events are a work in progress and are subject to change.
        """

class ExposureProfile:
    """Weighted net exposures by future year fraction in one reporting currency."""

    def __init__(
        self, times: list[float], paths: list[list[float]], *,
        weights: list[float] | None = None, quantile: float = 0.95,
    ) -> None: ...
    def records(self) -> Records:
        """Years, expected positive and negative magnitudes, and potential future exposure."""
        ...
    def adjustments(
        self, discounts: list[float], counterparty_survival: list[float],
        own_survival: list[float], funding_spreads: list[float], *,
        counterparty_recovery: float, own_recovery: float,
    ) -> dict[str, float]:
        """Return positive costs cva and fva, benefit dva and signed net adjustment."""
        ...
    def wrong_way_adjustments(
        self, discounts: list[float], conditional_survival: list[list[float]],
        own_survival: list[float], funding_spreads: list[float], *,
        counterparty_recovery: float, own_recovery: float,
    ) -> WrongWayRisk:
        """Pair every value path with its own counterparty survival curve."""
        ...

class WrongWayRisk:
    """Conditional valuation and its matched independent control."""

    @property
    def conditional(self) -> dict[str, float]:
        """Path-weighted CVA, DVA, FVA and net adjustment."""
        ...
    @property
    def independent(self) -> dict[str, float]:
        """Adjustments at the marginal survival curve under independence."""
        ...
    @property
    def marginal_survival(self) -> list[float]:
        """Average counterparty survival probabilities at each profile time."""
        ...
    @property
    def cva_change(self) -> float:
        """Conditional CVA less independent CVA in reporting currency."""
        ...

class MarginAgreement:
    """Two-way cash or security margin. Timing parameters count observations on the supplied grid."""

    def __init__(
        self, *, counterparty_threshold: float = 0., own_threshold: float = 0.,
        minimum_transfer: float = 0., independent_amount: float = 0.,
        initial_balance: float = 0., call_every: int = 1, settlement_lag: int = 0,
        margin_period: int = 0,
    ) -> None: ...
    def schedule(self, values: list[float]) -> Records:
        """Signed calls, settled and closeout balances, and net values by step."""
        ...
    def profile(
        self, times: list[float], paths: list[list[float]], *,
        weights: list[float] | None = None, quantile: float = 0.95,
    ) -> ExposureProfile:
        """Apply margin independently to each pre-collateral netting-set path."""
        ...
    def collateral_schedule(
        self, times: list[float], values: list[float], asset: CollateralPath,
    ) -> Records:
        """Mark settled and frozen collateral at each observation's price and haircut."""
        ...
    def collateral_profile(
        self, times: list[float], paths: list[list[float]], assets: list[CollateralPath], *,
        weights: list[float] | None = None, quantile: float = 0.95,
    ) -> ExposureProfile:
        """Apply one collateral path per signed value path before computing exposure."""
        ...
    def basket_schedule(
        self, times: list[float], values: list[float], basket: CollateralBasket,
    ) -> Records:
        """Return one row per asset and observation, including the net portfolio value."""
        ...
    def basket_profile(
        self, times: list[float], paths: list[list[float]], baskets: list[CollateralBasket], *,
        weights: list[float] | None = None, quantile: float = 0.95,
    ) -> ExposureProfile:
        """Apply one collateral basket per supplied netting-set value path."""
        ...

class CollateralAsset:
    """Deliverable collateral with annual net costs and optional unit and concentration caps."""

    def __init__(
        self, name: str, path: CollateralPath, costs: list[float], *, limit: float = 1.,
        inventory: float | None = None, group: str | None = None,
        switching_fee: float = 0., lot_size: float | None = None,
    ) -> None: ...

class CollateralBasket:
    """Cost-aware collateral allocation under asset and group limits."""

    def __init__(
        self, assets: list[CollateralAsset], *,
        group_limits: dict[str, float] | None = None, substitute: bool = True,
        holding_years: float = 1.,
    ) -> None: ...

class CollateralPath:
    """Prices and optional haircuts include time zero. Rates are annual decimals per interval."""

    def __init__(
        self, prices: list[float], *, haircuts: list[float] | None = None,
        rates: list[float] | None = None,
    ) -> None: ...

class BookCache:
    """Price independent markets relative to a fully pinned base snapshot."""

    def __init__(self, book: Book, base: MarketContext, *, workers: int = 4) -> None: ...
    def npv_on(self, market: MarketContext) -> tuple[float, int]:
        """Reporting-currency value and number of repriced trades."""
        ...
    def prices(self, markets: list[MarketContext]) -> list[tuple[float, int]]:
        """Value independent markets concurrently in input order."""
        ...
    def risk_on(self, market: MarketContext) -> tuple[RiskFrame, int]:
        """Risk frame and repriced count. The first partial call also records base risk."""
        ...

class RiskPool:
    """Snapshot a book for repeated aggregate risk on fully pinned markets."""

    def __init__(
        self, book: Book, *, workers: int = 4, tape_bytes: int = 4194304
    ) -> None: ...
    def risk_on(self, market: MarketContext) -> RiskFrame:
        """Price and differentiate the snapshot using reusable worker tapes."""
        ...

class FinancingLifecycle:
    """Immutable history created by Book.financing_lifecycle()."""
    def unwind(
        self, trade: str, *, effective_date: datetime.date | str,
        settlement_date: datetime.date | str, settlement_usd: float,
        cost_basis_usd: float, notional: float | None = None,
    ) -> FinancingLifecycle:
        """Return a new history. Omit notional to close the outstanding position.
        Supply signed USD cash and basis for the closed slice only."""
    def book_at(self, *, as_of: datetime.date | str) -> Book:
        """Reconstruct positions at close, excluding unwind cash."""
    def events(self, *, as_of: datetime.date | str) -> Records:
        """Effective unwinds with realized P&L and outstanding and settled cash.

        Lifecycle events are a work in progress and are subject to change.
        """

class Book:
    """A collection of trades valued together, carrying the market its verbs
    value against."""

    def __copy__(self) -> Book: ...
    def __deepcopy__(self, memo: dict) -> Book: ...
    def __init__(
        self,
        trades: list[tuple[str, Instrument, float]] | None = None,
        *,
        market: MarketContext | None = None,
        reporting_currency: str | None = None,
        name: str | None = None,
        portfolio: str | None = None,
        desk: str | None = None,
        business: str | None = None,
        trading_location: str | None = None,
        accounting_treatment: str | None = None,
        repo_valuation: RepoValuation | str | None = None,
        trs_funding_valuation: FundingValuation | str | None = None,
    ) -> None:
        """A book of `trades`, reporting in `reporting_currency`, on `market` — each
        optional, an empty book where all are omitted. ``Book(trades,
        market=market, reporting_currency="USD")`` is
        ``Book().extend(trades).reporting_in("USD")`` with `market` attached,
        stated once rather than as three verbs of which two change the book in
        place and one hands back another.

        ``repo_valuation`` sets the default for repo NPV, risk and P&L for all
        existing and later bookings. Use ``RepoValuation.NetCash`` (default,
        discounted on repo), ``OutstandingCash`` or ``Accrual``, or the corresponding
        strings. An explicit trade valuation overrides the book.

        `trades` is what `extend` takes and `trades()` hands back. A market
        attaches as `attach_market` attaches it, fetching what the book needs
        for the market's date where it has a data source.

        `name`, `portfolio`, `desk`, `business`, `trading_location` and
        `accounting_treatment` describe the book: free text, each unset unless
        stated, read back with `label` and used by a `Portfolio` to slice and
        group. They change no figure the book returns; `accounting_treatment`
        is a label like the others."""
    def __eq__(self, other: object) -> bool:
        """Whether `other` is a book of the same trades, reporting currency,
        scales, repo valuation and six descriptive fields. The market a book carries is not
        compared."""
    def labelled(self, **fields: str | None) -> Book:
        """A copy of this book with the fields given set: any of `name`,
        `portfolio`, `desk`, `business`, `trading_location` and
        `accounting_treatment`, as ``book.labelled(desk="RATES")``. The text is
        kept exactly as given; empty text, or `None`, leaves the field unset.
        This book is left as it was, and the copy carries its market. A name
        outside the six raises `ValueError` listing them. No figure the book
        returns reads a field: `accounting_treatment` changes no number."""
    def label(self, field: Dimension | str) -> str | None:
        """What this book holds for `field`: one of `name`, `portfolio`, `desk`,
        `business`, `trading_location` and `accounting_treatment`. `None` where
        it was never stated. Any other name raises `ValueError` listing the
        six."""
    def add(
        self,
        id: str,
        instrument: Instrument,
        quantity: float | None = None,
        *,
        dv01: float | None = None,
        cds_config: IsdaCdsConfig | None = None,
    ) -> Book:
        """Books `quantity` of `instrument` under `id` **in this book** and hands
        the same book back, so the call chains and a bare ``book.add(...)``
        books the trade all the same. The market the book carries stays.

        The three verbs that build a book — `add`, `extend`, `attach_market` —
        change it in place. The verbs that derive another book from it —
        `through`, `under`, `reporting_in`, `scaled` — hand back a new one and
        leave it as it was; ``copy.copy(book)`` is the book to add to without
        touching this one.

        An `id` is a label, not a key: booking under one already in the book
        adds a second position beside the first and replaces nothing, as the
        components of one FpML trade are booked under its one identifier.
        Every position keeps its own row in `trades()` and `npv_by_trade()`.

        `quantity` defaults to one: the instrument already carries its notional
        and its side, so a book of trades as confirmed states none. A position
        in several, or a sold one, states it — negative is sold.

        `dv01` sizes the position by its risk instead: money per basis point in
        the reporting currency, `10_000` for "10k". The quantity is solved on
        the book's market so the position's DV01 is `dv01` in magnitude; a
        positive target holds the instrument as built, a negative one short,
        and a swap's side is never changed. Give `quantity` or `dv01`, not
        both. A target with no market attached, a zero target, or an
        instrument with no rate DV01 raises `ValueError`.

        The book holds the instrument itself, not a copy: one instrument may be
        booked many times, or in many books, at the cost of a reference each."""
    def extend(self, trades: list[tuple[str, Instrument, float]]) -> Book:
        """Books every `(id, instrument, quantity)` of `trades` in this book, in
        order, and hands the same book back, as `add` does for one. A
        non-finite quantity is refused naming its trade, and nothing is
        booked."""
    def __len__(self) -> int: ...
    def attach_market(self, market: MarketContext | None = None) -> Book:
        """Attaches `market` to this book **in place**, returns the same book so
        the call chains, and fetches what the book needs for its date (today
        where it has none) from its data source.

        Unlike every `with_*` on `Book`, it changes its receiver and may do IO.
        The book handed back is the receiver itself, not a copy. A market
        holding everything the book reads attaches without IO; an offline one
        never fetches."""
    def market_context(self) -> MarketContext | None:
        """The market this book carries, or `None`. A call, as every reading of
        a book is."""
    def fetch_market_data(self, *, as_of: datetime.date | str) -> None:
        """Fetches what this book reads at `as_of` from its market's data
        source and keeps it — the explicit form of the fetch every verb makes,
        as the Rust book's `fetch_market_data`. Raises `SnapshotError` (or the
        source's own exception) on a refusal and leaves the market as it was."""
    def refresh_market_data(self, *, as_of: datetime.date | str) -> None:
        """Asks the market's data source again for every input the book's
        market fetched at `as_of`, and keeps the result, as
        `MarketContext.refresh` refreshes a market. Where the market fetched
        nothing at `as_of` no source is called. On a refusal it raises as
        `fetch_market_data` does and leaves the market as it was."""
    def last_fetch(self) -> Records:
        """What the last fetch asked for and got: `family`, `key`, `status`
        and `reason`, which a book's fetch leaves empty."""
    def recipe_ask(self, *, as_of: datetime.date | str | None = None) -> RecipeAsk | None:
        """The first half of a fetch: what a recipe source must answer before
        the demand at `as_of` can be stated, or `None` where nothing is asked."""
    def market_data_demand(
        self, *, as_of: datetime.date | str, recipes: list[RecipeSpec] = ...
    ) -> Demand:
        """`recipes` kept as the source's recipes for `as_of`, the market moved
        there, and that date's demand — empty where nothing is missing."""
    def install_market_data(self, demand: Demand, data: MarketData) -> None:
        """`data` built into the market at the demand's date and kept;
        `last_fetch()` written, on a refusal as well."""
    def npv(self, *, as_of: datetime.date | str | None = None) -> float:
        """The book's present value at `as_of` (the market's date, else today),
        fetching first whatever the book lacks there.

        The interpreter lock is released for the valuation, and the book is
        only read: several threads may value, risk and report one book at the
        same time, each getting the result it would get alone. That holds once
        the book's market is attached and needs nothing fetched at the date. A
        call that has to change the book — the first valuation's attach or
        fetch, `add`, `extend`, `attach_market` — raises `RuntimeError` while
        another call on the same book is in progress."""
    def financing_report(self, market: MarketContext, *, opening: MarketContext | None = None, by: str = "trade", counterparties: dict[str, str] | None = None, margin: MarginAgreement | None = None, trade_margin: dict[str, MarginAgreement | None] | None = None, variation_margin: dict[str, float] | None = None, pending_margin: dict[str, float] | None = None) -> Records:
        """USD balances, risk ladders and term changes by trade, book, counterparty, book_counterparty or total."""
    def financing_pnl(self, opening: MarketContext, closing: MarketContext) -> Records:
        """USD financing P&L by position between supplied snapshots.
        Unwind amounts enter on their effective dates. No data is fetched."""
    def financing_lifecycle(self) -> FinancingLifecycle:
        """Capture this book before recording financing unwinds."""
    def financing_risk(self, *, as_of: datetime.date | str | None = None, opening: MarketContext | None = None, margin: MarginAgreement | None = None, trade_margin: dict[str, MarginAgreement | None] | None = None, variation_margin: dict[str, float] | None = None, pending_margin: dict[str, float] | None = None) -> Records:
        """USD balances, MTM move and exposure by financing position.
        Without an opening market assume zero initial MTM and current FX.
        Trade terms override the default by unique ID. Positive USD balances
        and calls are receipts. Only settled variation margin reduces exposure."""
    def npv_by_trade(self, *, as_of: datetime.date | str | None = None) -> Records:
        """Each trade's value at `as_of` (the market's date, else today), with
        the columns ``trade, npv_ccy, npv_local, pnl_ccy, npv_pnl``: in the
        trade's own currency, quantity applied, and converted at spot into the
        P&L currency, the book's reporting one. ``npv_pnl`` sums to `npv()`; a
        mixed-currency book without `reporting_in` raises, as `npv()` does.
        One row per position in booking order: two positions booked under one
        id are two rows carrying that id, not one row netted."""
    def risk(self, *, as_of: datetime.date | str | None = None) -> RiskFrame:
        """One risk pass at `as_of`, held as a frame read on any axis, basis and
        aggregation without another pass. A book of more than 256 trades is
        risked in blocks across the machine's cores, as `report` describes."""
    @classmethod
    def from_fpml(
        cls,
        documents: list[str | tuple[str, str]],
        *,
        party: str | None = None,
        counterparties: list[Counterparty] | None = None,
        credit: dict[str, str] | None = None,
        securities: dict[str, FixedRateBond] | None = None,
        reporting_currency: str | None = None,
        strict: bool = False,
    ) -> FpmlBook:
        """A book of every trade `documents` hold, with what was not booked.

        Each document is its text, labelled by its one-based position, or a
        `(label, text)` pair. Every trade is read as `party`, its CSA from
        `counterparties`, its credit identities from `credit` and its bond
        from `securities`, as ``fpml.read_all`` reads them; each component is
        booked under the trade's identifier, or ``label#position`` where it
        states none. The book reports in `reporting_currency` where given.

        Returns an ``fpml.FpmlBook``: its ``book``, and its ``refusals``, a
        ``Records`` with the columns ``source, position, trade, element,
        reason``. With `strict`,
        the first refusal raises ``ValueError`` and nothing is booked — a
        ``ValueError`` as every FpML reading raises one, a document being the
        caller's input and no layer of the engine having run."""
    def reporting_in(self, currency: str) -> Book:
        """The book reporting in `currency`: every trade's value converted to that
        currency at the market's spot.
        """
    def through(self, lens: Lens) -> Book:
        """The book restricted to the trades `lens` admits."""
    def trades(self) -> list[Trade]:
        """The book's trades in booking order, each a `Trade`: a tuple of `(id,
        instrument, quantity)` whose three terms are also read by name. It
        unpacks and compares as the tuple it is, so `Book.extend` takes the
        list back."""
    def __iter__(self) -> Iterator[Trade]:
        """The book's trades in booking order — `for trade in book`."""
    def __contains__(self, id: object) -> bool:
        """Whether a trade is booked under `id`."""
    def __getitem__(self, id: str) -> Trade:
        """The trade booked under `id`.

        An id is a label, not a key, so this reads the **one** position booked
        under it: an id the book does not hold raises ``KeyError`` naming it,
        and an id several positions share raises ``KeyError`` saying how many
        — read those from `trades()`. A key that is not a string raises
        ``TypeError``."""
    def report(
        self,
        measures: Preset | Measure | str | Iterable[Preset | Measure | str],
        *,
        as_of: datetime.date | str | None = None,
    ) -> Records:
        """``measures`` is a list of measures or one measure alone
        (``book.report(hlx.risk.rates.DV01)``). They are presets, ``Measure`` values, or spellings — ``"npv"``,
        ``"delta:<axis>[:<basis>[:<aggregation>]][:<scale>]"`` or a preset's name
        — evaluated at `as_of` from one risk pass, one row per reading with the
        columns ``measure, label, value, scale, curve, date``. ``measure`` is the
        preset's name where the reading is one; ``scale`` is the unit ``value`` is
        in. The name is the **point** measured and never the route to it:
        ``"delta:rate"`` is the point ``DV01`` names, so its row is keyed
        ``DV01`` and differs from the preset's own only in ``scale`` — ``unit``
        against ``bp``, a factor of ten thousand. A report asked for both holds
        two ``DV01`` rows, told apart by that column:
        ``report.where(measure="DV01", scale="bp")``. ``label`` tells a measure's rows apart: a calibration instrument quoted at a
        tenor is labelled by that tenor alone (``1Y``), and its curve and pillar
        date are the ``curve`` and ``date`` columns, empty for a row that has
        none (a total, a bucket).

        A report that asks for no derivative — ``"npv"`` alone — is the plain
        valuation: nothing is recorded, and the value is `npv()` to the bit.
        A book of more than 256 trades is risked in blocks of up to that many,
        spread over the machine's cores; trades valued on a lattice, a tree or
        a finite pool fill a block sooner. Its value is still `npv()` to the bit
        and its derivatives are the same on any machine and any number of
        threads; they agree with a single pass over the whole book to rounding
        (twelve digits), not to the bit."""
    def report_by_trade(
        self,
        measures: Preset | Measure | str | Iterable[Preset | Measure | str],
        *,
        as_of: datetime.date | str | None = None,
    ) -> Records:
        """`measures` over each position alone: the rows `report` gives a book
        of that one trade, under a leading ``trade`` column carrying its id,
        with the columns ``trade, measure, label, value, scale, curve, date``.
        One risk pass per position, in booking order, on the market, reporting
        currency and scales this book carries; two positions booked under one
        id are two blocks of rows carrying that id. A first-order measure's
        rows sum over the trades to the book's own `report`:
        ``by_trade.where(trade="RCV-5Y", measure="PAR_DV01").one("value")``."""
    def scaled(self, scales: Scales) -> Book:
        """The book reporting each quantity kind in `scales` wherever a measure
        states no scale of its own.
        """
    def available_measures(self, *, as_of: datetime.date | str | None = None) -> Records:
        """The catalogued measures this book's trades can answer — where its
        market holds a snapshot at `as_of`, only those it can supply — as the
        catalogue's records. Never fetches."""
    def market_vega(self, fit: HullWhiteFit, *, as_of: datetime.date | str | None = None) -> Records:
        """Market vega per quoted swaption: `((expiry, end), vega)` rows, from
        **one** risk pass and the fit's quote sensitivities. The book's market
        must hold the fit pinned."""
    def under(self, scenario: Scenario, *, as_of: datetime.date | str | None = None) -> Book:
        """This book on its market under `scenario`: the fetch first, then the
        shock."""
    def credit_bumps(
        self, kind: Sensitivity | str, bump: float = 0.01, *, as_of: datetime.date | str | None = None
    ) -> Records:
        """A bumped sensitivity as `key, value` rows: `kind` is `correlation`,
        `recovery` (survival curve held) or `recovery-quote-held` (CDS quotes
        held)."""
    def implied_vol(
        self, premium: float | None = None, *, as_of: datetime.date | str | None = None
    ) -> float:
        """The one flat volatility under which every option in the book, priced at
        it, sums to `premium` — or, with none given, to the book's own value. The
        book must contain FX options on one pair, surface-engine European
        swaptions in one currency, or caps and floors on one currency cap surface."""
    def carry_roll(
        self, horizon: datetime.date | str, *, repo_spread: float = 0.0015
    ) -> CarryRollReport:
        """The book's carry and roll from its market's date to `horizon` — a
        date, or a tenor such as `"3M"` read forward from the market's date —
        on that market alone, with no fetch at the horizon.

        `cash` is what the book is paid after today and up to the horizon;
        `carry` its value with forwards realised (today's curves read forward
        to the horizon) less its value today; `roll` its value on a static
        curve (today's quotes rebuilt at the horizon) less that with forwards
        realised; `total` the three summed. Each is in money and in bp of the
        book's DV01. A cash bond's carry is net of funding at the market's
        repo curve for its currency, or else at the discount curve plus
        `repo_spread` (15bp by default), which the report lists as assumed.
        Vols, credit and inflation curves, marks, FX spots and bond spreads are
        held at today's values and listed as held.

        The market must hold quotes to rebuild: fetched from a source, or
        built with `MarketContext.with_recipe_quotes`. A horizon on or before
        the market's date raises `ValueError`."""
    def carry_roll_by_trade(
        self, horizon: datetime.date | str, *, repo_spread: float = 0.0015
    ) -> Records:
        """`carry_roll` one trade at a time, as one table: a leading `trade`
        column, then `leg`, `value` and `bp`, each trade's `bp` over its own
        DV01. The values sum across trades to the book's."""
    def explain_pnl(
        self,
        start: datetime.date | str,
        end: datetime.date | str,
        order: list[Axis | str] | None = None,
    ) -> ExplainReport:
        """The step-revaluation explain from `start` to `end`. Within one day
        the held snapshot is the start and a fresh fetch the end. Across days
        the end is the fetch at `end`, and the legs open with `cash`, paid
        after `start` and up to `end`, and `carry`, the book on `start`'s
        quotes rebuilt at `end` less its value at `start`.

        The reading between two **dates** of the market the book carries,
        fetching what either lacks. ``risk.explain_pnl(book, before, after)`` is
        the reading between two **markets** a caller holds — a scenario, a
        restated close — which does no IO and adds no cash or carry leg."""
    def predicted_pnl(self, start: datetime.date | str, end: datetime.date | str) -> PredictedPnl:
        """The predicted explain within one day, on the terms of `explain_pnl`;
        across days it is refused. Between two markets a caller holds, the
        reading is ``risk.predicted_pnl(book, before, after)``."""
    def reset_pnl(self, start: datetime.date | str, end: datetime.date | str) -> ResetPnl:
        """The reset P&L within one day, on the terms of `explain_pnl`; across
        days it is refused. Between two markets a caller holds, the reading is
        ``risk.reset_pnl(book, before, after)``."""

class Portfolio:
    """Several books held on one market and in one reporting currency.

    The portfolio owns both: a market, reporting currency or scales a member
    book carries itself are not read. Slice it with `matching`, group it with
    `by`, and read it as one book with `consolidated`; `report` and
    `explain_pnl` give value, risk and P&L by group from one call."""

    def __copy__(self) -> Portfolio: ...
    def __deepcopy__(self, memo: dict) -> Portfolio: ...
    def __init__(
        self,
        books: list[Book] | None = None,
        *,
        market: MarketContext | None = None,
        reporting_currency: str | None = None,
    ) -> None:
        """A portfolio of `books`, in that order, on `market` and reporting in
        `reporting_currency`: each optional, an empty portfolio where all are omitted.
        A market attaches as `attach_market` attaches it. The market a book
        carries itself is not read."""
    def __eq__(self, other: object) -> bool:
        """Whether `other` is a portfolio of equal books in the same order,
        reporting in the same currency. The market is not compared."""
    def __len__(self) -> int:
        """How many books the portfolio holds."""
    def financing_report(self, market: MarketContext, *, opening: MarketContext | None = None, by: str = "trade", counterparties: dict[str, str] | None = None, margin: MarginAgreement | None = None, trade_margin: dict[str, MarginAgreement | None] | None = None, variation_margin: dict[str, float] | None = None, pending_margin: dict[str, float] | None = None) -> Records:
        """USD balances, risk ladders and term changes by trade, book, counterparty, book_counterparty or total."""
    def books(self) -> list[Book]:
        """The member books, in portfolio order. Each carries its trades and
        its fields and no market: value a member through ``by("name")`` or
        ``matching(...)``, which hand back books on the portfolio's market."""
    def reporting_in(self, currency: str) -> Portfolio:
        """The portfolio reporting in `currency`: every figure it gives, and every
        book it hands back, is converted to that currency at the market's
        spots. Needed where the trades are in more than one currency."""
    def attach_market(self, market: MarketContext | None = None) -> Portfolio:
        """Attaches `market` to this portfolio **in place**, returns the same
        portfolio, and fetches what all its books need for `market`'s date
        from the market's data source, as `Book.attach_market` does. With no
        `market`, an undated `MarketContext()` carrying the default source."""
    def market_context(self) -> MarketContext | None:
        """The market this portfolio carries, or `None`."""
    def fetch_market_data(self, *, as_of: datetime.date | str) -> None:
        """Fetches what the whole portfolio reads at `as_of` from its market's
        data source and keeps it: one fetch for all the books, and none where
        the market already holds everything. On a refusal the market is left
        as it was."""
    def refresh_market_data(self, *, as_of: datetime.date | str) -> None:
        """Asks the market's data source again for every input the portfolio's
        market fetched at `as_of`, and keeps the result, as
        `Book.refresh_market_data` does for one book. On a refusal the market
        is left as it was."""
    def matching(self, **fields: str | None) -> Portfolio:
        """The portfolio of the member books that hold every value given, as
        ``portfolio.matching(desk="RATES", trading_location="LDN")``, in their
        original order and on the same market and reporting currency. Values
        are compared exactly. Empty text, or `None`, selects the books where
        the field is unset. A selection no book meets is an empty portfolio. A
        name outside `name`, `portfolio`, `desk`, `business`,
        `trading_location` and `accounting_treatment` raises `ValueError`."""
    def by(self, *fields: Dimension | str) -> list[tuple[tuple[str, ...], Book]]:
        """One book per distinct combination of the fields named, as
        ``portfolio.by("desk", "trading_location")``: a list of `(key, book)`,
        in the order each combination first appears among the member books.
        `key` is a tuple with one text per field, empty where a book leaves
        the field unset. Each book holds its members' trades, is on the
        portfolio's market and reporting currency, and carries the fields its
        members share, so every book verb applies to a group. With no field
        there is one group, the consolidated book."""
    def consolidated(self) -> Book:
        """One book holding every member book's trades, member by member in
        portfolio order, on the portfolio's market and reporting currency. Its
        value and risk are those of a book built from the same trades: risk is
        one pass over all of them, netted across books. Instruments are shared
        with the member books, not copied."""
    def report(
        self,
        measures: Preset | Measure | str | Iterable[Preset | Measure | str],
        *,
        as_of: datetime.date | str | None = None,
        by: str | list[str] | None = None,
    ) -> Records:
        """`measures` by group: the rows `Book.report` gives each group's book,
        under one leading text column per field named in `by`, the groups in
        the order ``by(...)`` gives them. `by` is a field name or a list of
        them; without it the table is the consolidated book's report, with no
        leading column. Each group is one risk pass over its own trades, so a
        first-order measure sums across the groups to the consolidated figure.
        `as_of` defaults to the market's date, and what the portfolio lacks
        there is fetched once for all its books."""
    def explain_pnl(
        self,
        start: datetime.date | str,
        end: datetime.date | str,
        order: list[Axis | str] | None = None,
        *,
        by: str | list[str] | None = None,
    ) -> PortfolioExplain:
        """The P&L explain of the portfolio from `start` to `end`, and each
        group's legs, on the terms of `Book.explain_pnl`.

        The portfolio fetches each date once for all its books, whatever `by`
        names, and explains the whole and every group between the same two
        markets, so each leg summed over the groups is the portfolio's.
        `total()` is the portfolio's own `ExplainReport`; `records()` is the
        groups' legs as one table. `by` is a field name or a list of them. The
        portfolio keeps the ending market, so a later call at `end` fetches
        nothing; where the explain fails it keeps the market it had."""

class SmoothedCalibration:
    """A discount curve fitted globally, trading repricing error for forward smoothness."""

    def curve(self) -> DiscountCurve:
        """The fitted curve."""
    def residuals(self) -> Records:
        """One row per calibration instrument in solve order: `pillar`, `quote`, and `residual` —
        the repriced quote less the declared one, in the quote's units.
        """
    def roughness(self) -> float:
        """The sum of squared jumps in the segment forward at the interior pillars."""
    def smoothness(self) -> float:
        """The smoothness the curve was fitted at."""
    def iterations(self) -> int:
        """Levenberg–Marquardt iterations that proposed an accepted step."""

class CalibratedBaseCorrelation:
    """A base-correlation curve solved from a tranche capital structure, and how it was reached."""

    def curve(self) -> BaseCorrelation:
        """The solved curve: one correlation per detachment."""
    def solves(self) -> Records:
        """One row per tranche in solve order: `pillar` (the tranche index),
        `iterations`, `residual`.
        """

class CalibratedInflation:
    """An inflation curve solved from zero-coupon inflation swaps, and how it was reached."""

    def curve(self) -> InflationCurve:
        """The solved curve: one index-level node per calibration instrument, retaining its calibration instruments."""
    def solves(self) -> Records:
        """One row per calibration instrument in solve order: `pillar`, `iterations`, `residual`."""
    def calibration_instruments(self) -> Records:
        """The calibration instruments this curve reprices: `pillar` and `quote` per calibration instrument."""
    def jacobian(self) -> list[list[float]]:
        """`∂level/∂q` row-major: `jacobian[node][calibration_instrument]`."""

class CalibratedSurvival:
    """A survival curve solved from credit default swaps, and how it was reached."""

    @property
    def cds_config(self) -> IsdaCdsConfig | None:
        """Resolved single-name CDS valuation settings."""
    def curve(self) -> SurvivalCurve:
        """The solved curve — ISDA piecewise-flat hazards, or a default
        density — one parameter per calibration instrument, preserving the calibration inputs for
        `with_credit_curve`.
        """
    def solves(self) -> Records:
        """One row per calibration instrument in solve order: `pillar`, `iterations`, `residual`."""
    def calibration_instruments(self) -> Records:
        """The calibration instruments this curve reprices: `pillar` and `quote` per calibration instrument, in
        solve order — the same order as the curve's parameters.
        """
    def jacobian(self) -> list[list[float]]:
        """`∂p/∂q` row-major: `jacobian[parameter][calibration_instrument]` is how far that
        parameter — a segment's hazard, or a pillar's density — moves per
        unit move in that calibration instrument's quote.
        """

class Preset:
    """A named risk measure — `DV01`, `PAR_LADDER`, `CS01` — and the scale it reports in."""

    @property
    def name(self) -> str:
        """The name a report row is keyed by."""
    @property
    def asset_class(self) -> AssetClass | None:
        """The asset class it is filed under — `rates`, `credit`, `fx`,
        `inflation` — or `None` for `NPV`.
        """
    @property
    def measure(self) -> str:
        """The measure's spelling, with its stated scale where one was stated."""
    @property
    def default_scale(self) -> Scale:
        """The scale it reports in by default, when nothing else states one."""
    @property
    def how(self) -> str:
        """`report`, or the method that computes it outside a report."""
    @property
    def requires(self) -> str:
        """What the market must hold beyond the trades' own curves."""
    def per(self, scale: Scale | str) -> Preset:
        """This preset restated at `scale` — a `Scale`, or `unit`, `bp`, `pct`,
        `volpt` or `x<factor>`. It keeps its name; the report's `scale` column
        says which.
        """
    def __eq__(self, other: object) -> bool: ...
    def __hash__(self) -> int: ...

class Scales:
    """A book's default scale per quantity kind: rate, spread, vol, recovery, correlation, fx, price."""

    def __init__(self, **kinds: Scale | str) -> None: ...
    def get(self, kind: QuantityKind | str) -> str | None:
        """The scale stated for `kind`, or `None`."""

NPV: Preset
rates_measures: types.ModuleType
credit_measures: types.ModuleType
curve_helpers: types.ModuleType
fx_measures: types.ModuleType
inflation_measures: types.ModuleType
equity_measures: types.ModuleType

def catalogue() -> Records:
    """Every preset the library names, as records: `name`, `class`, `measure`,
    `scale`, `how`, `requires`.
    """

class RiskFrame:
    """One risk pass and the market it was taken against, read on any axis, basis and aggregation."""

    def read(
        self,
        axis: Axis | str,
        basis: Basis | str = "zero",
        aggregation: Aggregation | str = "total",
        scale: Scale | str = "unit",
        *,
        buckets: list[Period | str] | None = None,
    ) -> Records:
        """The reading on `axis`: `label`, `curve`, `date`, `value` per
        row.
        `basis` is `zero` (the curve nodes' own quotes) or `par` (flipped
        through each curve's ladder); `aggregation` is `total`, `bucketed`,
        `by_curve` or `ladder`; `scale` is `unit`, `bp`, `pct`, `volpt` or
        `x<factor>`. Each takes its class or its spelling.

        `bucketed` reports on the market's own input buckets: one row per
        tenor the curves at risk were quoted at (`1Y`, `3Y`, `5Y`), each
        pillar's risk under the tenor that solved it and a zero row where
        there is none. Curves quoted at no tenor fall back to a fixed `1y`,
        `2y`, `5y`, `10y`, `30y`, `30y+` ladder.

        `buckets` buckets the reading on the caller's own edges (`["18M",
        "3Y"]`, each a tenor or a Period) instead: a
        bucket up to each edge, labelled by it, then one past the last
        (`3Y+`). It is the `bucketed` aggregation on those edges, so any other
        `aggregation` beside it raises, as do no edges, or edges not positive
        and rising.
        """
    def npv(self) -> float:
        """The book's value in the pass this frame holds."""
    def valuation_date(self) -> datetime.date | None:
        """The valuation date of the market the pass was taken against."""
    def financing_risk(self, *, opening: MarketContext | None = None, margin: MarginAgreement | None = None, trade_margin: dict[str, MarginAgreement | None] | None = None, variation_margin: dict[str, float] | None = None, pending_margin: dict[str, float] | None = None) -> Records:
        """USD balances, MTM move and exposure by financing position.
        Without an opening market assume zero initial MTM and current FX.
        Trade terms override the default by unique ID. Positive USD balances
        and calls are receipts. Only settled variation margin reduces exposure."""
    def risk(self) -> Records:
        """The raw input sensitivities the pass produced: `input`, `value`."""

class Tolerance:
    """Calibration solver tolerances and iteration limits. Unspecified values use the core defaults."""

    def __init__(
        self,
        residual: float | None = None,
        step: float | None = None,
        max_iterations: int | None = None,
        max_backtracks: int | None = None,
        max_sweeps: int | None = None,
    ) -> None: ...
    def residual(self) -> float:
        """Residual below which a pillar is solved, in the instrument's units."""
    def step(self) -> float:
        """Newton step below which the parameter is taken as converged."""
    def max_iterations(self) -> int:
        """Iterations allowed per pillar."""
    def max_backtracks(self) -> int:
        """Halvings allowed of one Newton step."""
    def max_sweeps(self) -> int:
        """Full-curve sweeps allowed after the sequential pass."""

class CalibrationInstrument:
    """A calibration instrument declares its pillar, underlying instrument and quote kind."""

    @staticmethod
    def par(pillar: datetime.date | str, instrument: Instrument, quote: float) -> CalibrationInstrument:
        """Use the quoted par rate and target zero present value."""
    @staticmethod
    def spread(pillar: datetime.date | str, instrument: Instrument, quote: float) -> CalibrationInstrument:
        """Apply the spread to the floating leg and target zero present value."""
    @staticmethod
    def priced(
        pillar: datetime.date | str,
        instrument: Instrument,
        quote: float,
        money_per_quote: float,
        settlement: datetime.date | str | None = None,
    ) -> CalibrationInstrument:
        """The instrument worth `quote × money_per_quote` — on `settlement`, when
        the price is for a later date than the curve's reference."""
    @staticmethod
    def upfront(pillar: datetime.date | str, cds: Instrument, upfront: float) -> CalibrationInstrument:
        """An upfront-quoted credit default swap: the contract without its
        upfront, priced at `upfront` per unit notional.
        """
    def pillar(self) -> datetime.date:
        """The pillar date."""
    def quote(self) -> float:
        """The declared quote, in its own units."""
    def kind(self) -> QuoteKind:
        """Which quantity the quote is: ``QuoteKind.Par``, ``QuoteKind.Spread``
        or a price carrying its scale."""
    def tenor(self) -> str | None:
        """The tenor the calibration instrument was quoted at (``5Y``), where it was built from one —
        what labels its column of a par ladder beside the pillar date."""
    def label(self) -> str:
        """How a ladder labels this calibration instrument's column: its tenor (``5Y``), else the
        label it was built with — a futures contract (``DEC26``), a FRA's months
        (``3x6``) — else its pillar date.
        """
    def instrument(self) -> Instrument:
        """The underlying instrument, to be priced back on a solved curve."""

class JointCalibration:
    """Several curves solved together, each under its first role."""
    def curves(self) -> list[tuple[str, DiscountCurve]]:
        """The solved curves as `(role, DiscountCurve)` pairs, in the order given."""
    def curve(self, role: str) -> DiscountCurve:
        """The curve solved under `role`; a role no curve carries is a `ValueError`."""
    def iterations(self) -> int:
        """The Newton iterations the joint solve took."""
    def residual(self) -> float:
        """The largest absolute calibration instrument residual at the solution."""

class Calibration:
    """A calibrated curve and how it was reached."""

    def curve(self) -> DiscountCurve:
        """The solved curve."""
    def solves(self) -> Records:
        """One row per calibration instrument in solve order: `pillar`, `iterations`, `residual`.

        `pillar` and `iterations` are counts, and arrive as floats: a column
        carries text, a number or a date, and widening that set for two
        diagnostic columns would change every producer of a table.
        """
    def sweeps(self) -> int:
        """How many full-curve sweeps moved a pillar after the sequential pass."""
    def calibration_instruments(self) -> Records:
        """The calibration instruments this curve reprices: `(maturity, quote)` per calibration instrument, in solve
        order — the same order as the curve's pillars.
        """
    def jacobian(self) -> list[list[float]]:
        """`∂z/∂q` row-major: `jacobian[pillar][calibration_instrument]` is how far that pillar's
        parameter moves per unit move in that calibration instrument's quote.

        The transform behind a par-basis risk number. A caller rarely needs it
        directly — `Book.report` flips through it — but a desk checking a hedge
        ratio by hand does.
        """
    def jacobian_engine(self) -> JacobianEngine:
        """Which engine built `jacobian()`: ``JacobianEngine.Lanes`` for the
        tape-free forward passes, or the reverse engine, whose ``sweeps()``
        counts the sweeps its one recording was read back in."""
    def interpolation(self) -> Interpolation:
        """The interpolation scheme the ladder solved under."""

class HullWhiteFit:
    """A fitted Hull-White volatility and what the fit knows about it."""

    def sigma(self) -> float | Records:
        """The fitted volatility: a float for a flat fit, a `Records` of `end`
        and `sigma` — one row per piece — for a piecewise one."""
    def shape(self) -> SigmaShape:
        """The shape the fit ran in, `flat` or `piecewise`."""
    def mean_reversion(self) -> float:
        """The fixed or jointly fitted mean reversion."""
    def currency(self) -> str:
        """The currency whose curve and quotes were fitted."""
    def evaluations(self) -> int:
        """Number of objective evaluations used by the solver."""
    def fits(self) -> Records:
        """One row per strip point: `(expiry, end, market, model, vol_misfit)`."""
    def quote_sensitivities(self) -> Records:
        """Joint fits add d_mean_reversion_d_vol. Sigma sensitivities follow from the optimality condition
        rather than a re-calibration: `expiry`, `end`, `d_sigma_d_vol` per quote
        for a flat fit; per (piece, quote) pair, with the piece's end date first
        as `piece`, for a piecewise one. A point read off the swaption surface
        (see `surface_points`) has no quote and no row.
        """
    def surface_points(self) -> list[tuple[datetime.date, datetime.date]]:
        """The strip points read at the money off the currency's swaption
        surface, because no flat vol was pinned for them, as `(expiry, end)`."""

class PredictedPnl:
    """The predicted explain: first order from risk plus one second-order pass."""

    def records(self) -> Records:
        """Each market input's contribution, `(input, risk × move)`."""
    def by_axis(self) -> Records:
        """The rows summed by axis, `(axis, contribution)`; `None` for an input
        on no axis.
        """
    def first_order(self) -> float:
        """The sum of the first-order rows."""
    def quadratic(self) -> float:
        """The one-pass second-order term along the move."""
    def own_gamma(self) -> Records:
        """The quadratic's own-gamma terms, `(axis, value)` per axis group that
        moved, an empty axis for the inputs on no axis.
        """
    def cross_gamma(self) -> Records:
        """The quadratic's cross-gamma terms, `(axis, other, value)` per pair
        of moved groups, one symmetric number each.
        """
    def gamma_closure(self) -> float:
        """`quadratic` less the own and cross terms: round-off, reported as a
        health check of the split.
        """
    def resets(self) -> float:
        """The reset step: the exact revaluation from each new print's forecast
        to the print, for the prints `after` holds and `before` does not; zero
        when there are none. `resets + first_order + quadratic + residual` is
        `actual`.
        """
    def before(self) -> float:
        """The value before the move — with each new print standing at the
        forecast it replaced, where there are any.
        """
    def after(self) -> float:
        """The value after the move."""
    def actual(self) -> float:
        """`after − before`."""
    def residual(self) -> float:
        """What the reset step and the first and second order together leave
        unexplained.
        """

class ExplainReport:
    """The step-revaluation explain: the prints that became known first, then
    one leg per axis, telescoping exactly.
    """

    def records(self) -> Records:
        """The legs, `(axis, contribution)`: across days `cash` and `carry`
        first, then `resets` where the ending market publishes prints the
        starting one lacks, then the axes, and last the empty-axis leg, what no
        axis explains.
        """
    def order(self) -> list[str]:
        """The axis order the legs were taken in."""
    def before(self) -> float:
        """The value before the move."""
    def after(self) -> float:
        """The value after the move."""
    def cash(self) -> float:
        """The cash paid between the two dates; zero within one day."""
    def actual(self) -> float:
        """`after − before + cash`."""
    def explained(self) -> float:
        """The sum of the legs."""

class PortfolioExplain:
    """A portfolio's P&L explain: the whole's, and each group's legs."""

    def total(self) -> ExplainReport:
        """The portfolio's own explain_pnl, as `Book.explain_pnl` gives it for the
        consolidated book: its starting value, ending value, cash and legs."""
    def records(self) -> Records:
        """The groups' legs as one table: a text column per field grouped by,
        then `axis` and `value` as `ExplainReport.records()` names them. Each
        group lists the legs the portfolio's explain lists, in that order.
        With no grouping the table is the portfolio's own legs."""

class CarryRollReport:
    """A book's carry and roll to a horizon: `cash`, `carry`, `roll` and
    `total`, each in money and in bp of the book's DV01, with the inputs held
    at today's values and those assumed.
    """

    def records(self) -> Records:
        """The legs as a table: `leg` (`cash`, `carry`, `roll`, `total`),
        `value` in the reporting currency, and `bp`, the value over the
        magnitude of the book's DV01 — NaN where the book has none.
        """
    def amount(self, leg: CarryRollLeg | str) -> float:
        """The money amount of `leg`: `"cash"`, `"carry"`, `"roll"` or `"total"`."""
    def bp(self, leg: CarryRollLeg | str) -> float | None:
        """`leg` in basis points of the book's DV01, or `None` where the book
        has no DV01."""
    def as_of(self) -> datetime.date:
        """The market's date."""
    def horizon(self) -> datetime.date:
        """The horizon, as a date."""
    def currency(self) -> str | None:
        """The currency every value is in; `None` for an empty book."""
    def dv01(self) -> float:
        """The book's DV01 today, money per basis point, signed as the risk
        pass reports it."""
    def held(self) -> list[str]:
        """The inputs held at today's values at the horizon, by identity."""
    def assumed(self) -> list[str]:
        """The inputs assumed rather than read, such as
        `"repo(ZAR) = discount(ZAR) + 15bp flat"`."""

class IndexSkew:
    """One term structure of hazard multipliers every constituent is scaled by."""
    def segments(self) -> list[tuple[datetime.date, float]]:
        """`(pillar, factor)` pairs; each factor applies up to its pillar."""
    def adjust(self, curve: SurvivalCurve) -> SurvivalCurve:
        """`curve` scaled by this skew."""
    def adjusted_market(
        self, market: MarketContext, constituents: list[tuple[str, float]]
    ) -> MarketContext:
        """`market` with every constituent re-pinned under its adjusted curve.
        A constituent is a full `ENTITY/SENIORITY/DOCCLAUSE` spelling, or a
        bare entity on the standard North American tier and clause, keyed in
        the index's currency."""

class IndexSettlement:
    """What a credit event settles on an index position, signed to the holder."""
    def entity(self) -> str:
        """The defaulted entity."""
    def event_date(self) -> datetime.date:
        """The event date."""
    def protection(self) -> float:
        """The protection on the defaulted weight."""
    def accrued(self) -> float:
        """The premium accrued on the defaulted weight."""

class TrancheSettlement:
    """What a credit event settles on a tranche position, and where it
    leaves the tranche on the surviving pool."""
    def entity(self) -> str:
        """The defaulted entity."""
    def event_date(self) -> datetime.date:
        """The event date."""
    def protection(self) -> float:
        """The loss the tranche absorbs, signed to the holder."""
    def write_down(self) -> float:
        """The recovered amount written off the tranche's notional from the top."""
    def accrued(self) -> float:
        """The premium accrued on the notional removed, signed to the holder."""
    def attach(self) -> float:
        """The attachment after the event, on the surviving pool."""
    def detach(self) -> float:
        """The detachment after the event, on the surviving pool."""

class IsdaCdsConfig:
    """Immutable single-name CDS settings. Direct numerics can lose precision near zero."""
    def __init__(
        self,
        *,
        accrual_bias: AccrualBias | str = "half_day",
        forwards_in_coupon_period: ForwardsInCouponPeriod | str = "piecewise",
        numerical_fix: NumericalFix | str = "automatic",
        settlement_date_flows: SettlementDateFlows | str = "exclude",
    ) -> None: ...
    @property
    def accrual_bias(self) -> AccrualBias:
        """Proportional accrual offset, half_day or none."""
    @property
    def forwards_in_coupon_period(self) -> ForwardsInCouponPeriod:
        """Integrate over piecewise forwards or flat coupon intervals."""
    @property
    def numerical_fix(self) -> NumericalFix:
        """Numerical treatment, automatic, taylor or none."""
    @property
    def settlement_date_flows(self) -> SettlementDateFlows:
        """Include or exclude equal-date premium and settlement flows."""
    @staticmethod
    def helixio_default() -> IsdaCdsConfig:
        """The default pricing conventions."""
    @staticmethod
    def half_day_flat() -> IsdaCdsConfig:
        """Taylor integration with half-day bias and flat forwards."""
    @staticmethod
    def no_bias_flat() -> IsdaCdsConfig:
        """Taylor integration with zero bias and flat forwards."""
    @staticmethod
    def no_bias_piecewise() -> IsdaCdsConfig:
        """Taylor integration with zero bias and internal curve pillars."""

class CdsDiagnostics:
    """Each part of a credit default swap's value, signed as it enters that
    value, and the risky annuity behind its quote."""

    @property
    def cds_config(self) -> IsdaCdsConfig:
        """Resolved single-name CDS valuation settings."""
    @property
    def premium(self) -> float:
        """The survival-weighted premium leg."""
    @property
    def accrual(self) -> float:
        """The premium accrued to the default date."""
    @property
    def rebate(self) -> float:
        """The accrual the first coupon charges for but protection did not cover,
        returned at settlement.
        """
    @property
    def upfront(self) -> float:
        """The upfront, as money rather than a decimal of the notional."""
    @property
    def protection(self) -> float:
        """The protection leg: the default-time integral over the contract's grid."""
    @property
    def annuity(self) -> float:
        """The risky annuity at unit coupon, which the quote divides by. Unsigned:
        a per-unit-coupon cost rather than a value.
        """
    def npv(self) -> float:
        """The contract's value: the parts, already signed, added up."""

class CreditLinkedSwapDiagnostics:
    """Each part of a credit-linked swap's value, in the trade currency, signed
    as it enters that value, in five parts. The parts sum to
    `npv()`."""

    @property
    def independent(self) -> float:
        """The independent legs: discounted, whatever happens."""
    @property
    def contingent(self) -> float:
        """The contingent legs' scheduled payments, survival-weighted."""
    @property
    def contingent_accrual(self) -> float:
        """The contingent legs' accrual settled on default."""
    @property
    def default_payments(self) -> float:
        """The default legs: paid on default, scaled by the loss."""
    @property
    def recovery_payments(self) -> float:
        """The recovery legs: paid on default, scaled by the recovery."""
    def npv(self) -> float:
        """The swap's value: the parts added up."""

class FxOptionDiagnostics:
    """What an FX option resolved to when it was priced."""

    @property
    def forward(self) -> float:
        """The covered-interest-parity forward to delivery, quote per one base."""
    @property
    def strike(self) -> float:
        """The absolute strike the option priced at."""
    @property
    def vol(self) -> float:
        """The vol read off the surface at that strike."""
    @property
    def delta(self) -> float:
        """The signed delta at that strike under the surface's convention."""
    @property
    def expiry_years(self) -> float:
        """Time to expiry in the surface's measure, years."""

class BondFutureOptionDiagnostics:
    """What a bond future option is priced from, per 100."""

    @property
    def futures_price(self) -> float:
        """The quoted futures price."""
    @property
    def vol(self) -> float:
        """The vol read at the option's expiry and strike."""
    @property
    def vol_convention(self) -> VolConvention:
        """`"lognormal"` or `"normal"`."""
    @property
    def time(self) -> float:
        """The option's life in the surface's time measure, in years."""
    @property
    def discount(self) -> float:
        """The discount factor to expiry — 1 for a futures-style option."""
    @property
    def european(self) -> float:
        """The European value, per 100."""
    @property
    def early_exercise(self) -> float:
        """What early exercise adds, per 100."""
    @property
    def critical_price(self) -> float | None:
        """The Barone-Adesi-Whaley critical futures price, where it applies."""
    def __repr__(self) -> str: ...

class BondOptionDiagnostics:
    """What a bond option resolved to when it was priced."""

    @property
    def forward_dirty(self) -> float:
        """Forward dirty price per 100 at exercise settlement."""
    @property
    def forward_yield(self) -> float:
        """Forward yield on the dirty forward, compounded at the coupon
        frequency.
        """
    @property
    def forward_duration(self) -> float:
        """Forward modified duration at the forward yield, in years."""
    @property
    def yield_vol(self) -> float:
        """The yield vol read at `(expiry, forward_duration)`."""
    @property
    def price_vol(self) -> float:
        """The price vol after the duration conversion: absolute per 100 under
        Normal, relative under Lognormal.
        """
    @property
    def accrued_at_exercise(self) -> float:
        """Accrued per 100 at exercise settlement."""
    @property
    def dirty_strike(self) -> float:
        """The dirty cash strike per 100."""
    @property
    def expiry_years(self) -> float:
        """Expiry in years, Act/365F from valuation."""

class BondFuture:
    """A bond future: a delivery date and its resolved deliverable basket."""

    def delivery(self) -> datetime.date:
        """The delivery date the basket forwards to."""
    def keys(self) -> list[str]:
        """The rows' keys, in basket order."""

class DeliverableAnalysis:
    """One deliverable's analytics at a quoted futures price."""

    def key(self) -> str:
        """The row's name — the key its basket entry carried."""
    def conversion_factor(self) -> float:
        """Its exchange-published conversion factor."""
    def spot_clean(self) -> float:
        """Spot clean price per 100, settling on the valuation date."""
    def forward_clean(self) -> float:
        """Forward clean price per 100 at delivery, on the carry curve."""
    def carry_tier(self) -> RepoTier | None:
        """Which cascade calibration instrument supplied the carry curve — `"security"`,
        `"group"`, `"currency"` — or `None` for the discount-curve fallback.
        """
    def basis(self) -> float:
        """The gross basis: `spot_clean − F·CF`."""
    def net_basis(self) -> float:
        """`forward_clean − F·CF`."""
    def interim_coupons(self) -> float:
        """Coupons per 100 the deliverable pays after the valuation date and on
        or before delivery.
        """
    def repo_day_count(self) -> DayCountFraction:
        """The day count `implied_repo` is quoted on."""
    def implied_repo(self) -> float:
        """The simple financing rate the invoice implies, each interim coupon
        reinvested to delivery at the same rate:
        `(I + Σcᵢ − P) / (P·τ − Σcᵢ·τᵢ)`, on `repo_day_count`.
        """

class BondFutureAnalysis:
    """The basket analysis: the rows, the CTD, the theoretical price."""

    def rows(self) -> list[DeliverableAnalysis]:
        """One row per deliverable, in basket order."""
    def ctd(self) -> str:
        """The cheapest-to-deliver row's key: the minimum net basis."""
    def ctd_index(self) -> int:
        """The cheapest-to-deliver row's position in `rows()` — the same row
        `ctd` names, typed, so a cross-language check compares an index
        rather than a label."""
    def theoretical_price(self) -> float:
        """`forward_clean(CTD) / CF(CTD)`."""

class Reconciliation:
    """The two explains aligned by axis."""

    def records(self) -> Records:
        """`(axis, predicted, explained, difference, own_gamma, cross_gamma,
        residual)` per leg: the first-order term from risk, the ladder's leg,
        the leg less the prediction, and that difference decomposed into the
        leg's own gamma, its cross gamma with the axes moved before it, and
        the residual the two leave. The `resets` row, present when a print
        became known, has both terms equal to the reset step and the three
        decomposed terms zero.
        """
    def total_difference(self) -> float:
        """The sum of the rows' differences."""
    def total_residual(self) -> float:
        """The sum of the rows' residuals: the prediction's closure plus
        residual within round-off.
        """

class ResetPnl:
    """The reset step read per print: what each print the ending market holds
    and the starting market does not made against the forecast it replaced.
    """

    def records(self) -> Records:
        """One row per print published or restated, in date order: `index`,
        `date`, `forecast` (what the print replaced — the index's own forecast
        off the starting market's projection curve, at the curve's reference
        date where the print is dated before it, or the value the starting
        market held for a restated print), `print`, `move_bp`, `risk_bp` (the
        book's sensitivity to the print on the ending market, per basis point)
        and `pnl`, the exact revaluation from the forecast to the print with
        the earlier prints already published.
        """
    def before(self) -> float:
        """The book's value with each print standing at the forecast it
        replaced: what the book carried while the prints were projected.
        """
    def after(self) -> float:
        """The book's value with every print published."""
    def total(self) -> float:
        """The step itself, `after − before`, which the rows' `pnl` sum to and
        the explain's `resets` leg carries.
        """

class LinearPerpetual:
    """A linear perpetual future on any underlying, with no expiry.

    `multiplier` is units of the underlying per contract. `quote` and
    `settlement` name assets, such as ``"USDC"``, and must match: see
    `InversePerpetual` and `QuantoPerpetual` for others. `quantity_increment` is the smallest
    step in size, where the venue states one. Keep other venue data, such as
    price ticks, trading hours and funding schedules, with the caller."""

    def __init__(
        self,
        underlying: str,
        *,
        quote: str,
        settlement: str,
        multiplier: float = 1.0,
        quantity_increment: float | None = None,
    ) -> None: ...
    @property
    def underlying(self) -> str:
        """What the contract is on."""
    @property
    def quote(self) -> str:
        """The asset prices are quoted in."""
    @property
    def settlement(self) -> str:
        """The asset P&L, funding and fees are paid in."""
    @property
    def multiplier(self) -> float:
        """Units of the underlying per contract."""
    @property
    def quantity_increment(self) -> float | None:
        """The smallest step in size, in contracts, or `None`."""
    def check_quantity(self, quantity: float) -> None:
        """Raises `ValueError` unless `quantity` is finite and a whole number of
        quantity increments."""
    def notional(self, quantity: float, price: float) -> float:
        """The signed notional of `quantity` contracts at `price`, in the
        settlement asset."""

class InversePerpetual:
    """A perpetual future worth a fixed amount of its quote asset, which pays in
    its underlying.

    `multiplier` is units of the quote asset per contract. From price `a` to `b`,
    `q` contracts earn `q * multiplier * (1/a - 1/b)` of the underlying.
    `quantity_increment` is the smallest step in size, where the venue states
    one. Raises `ValueError` for a blank name or a number that is not positive.

    Currency exposure: the P&L is paid in the underlying, so a realised amount
    in the underlying depends only on the entry and exit prices. An open
    position's amount in the underlying also moves with its mark, because the
    mark is the contract's price. A caller who reads it in the quote asset
    multiplies it by the underlying's price at that time."""

    def __init__(
        self,
        underlying: str,
        *,
        quote: str,
        multiplier: float = 1.0,
        quantity_increment: float | None = None,
    ) -> None: ...

    @property
    def underlying(self) -> str:
        """What the contract is on, and the asset it pays in."""
    @property
    def quote(self) -> str:
        """The asset prices are quoted in."""
    @property
    def multiplier(self) -> float:
        """Units of the quote asset per contract."""
    @property
    def quantity_increment(self) -> float | None:
        """The smallest step in size, in contracts, or `None`."""
    def check_quantity(self, quantity: float) -> None:
        """Raises `ValueError` unless `quantity` is finite and a whole number of
        quantity increments."""
    def notional(self, quantity: float, price: float) -> float:
        """The signed notional of `quantity` contracts at `price`, in the
        underlying. It falls as the price rises."""

class QuantoPerpetual:
    """A perpetual future that pays in a third asset at a rate the contract fixes.

    `multiplier` is units of the underlying per contract, and `conversion_rate`
    units of `settlement` paid per unit of `quote`. It is no market rate and never
    moves. `quantity_increment` is the smallest step in size, where the venue
    states one. Raises `ValueError` for a blank name, a number that is not
    positive, or a settlement asset that is the quote or the underlying.

    Currency exposure: the P&L in the settlement asset is fixed by the rate, so a
    move in the market rate does not change it. A caller who converts it to the
    quote asset multiplies it by the market rate at that time."""

    def __init__(
        self,
        underlying: str,
        *,
        quote: str,
        settlement: str,
        conversion_rate: float,
        multiplier: float = 1.0,
        quantity_increment: float | None = None,
    ) -> None: ...

    @property
    def underlying(self) -> str:
        """What the contract is on."""
    @property
    def quote(self) -> str:
        """The asset prices are quoted in."""
    @property
    def settlement(self) -> str:
        """The asset P&L, funding and fees are paid in."""
    @property
    def conversion_rate(self) -> float:
        """Units of the settlement asset paid per unit of the quote asset."""
    @property
    def multiplier(self) -> float:
        """Units of the underlying per contract."""
    @property
    def quantity_increment(self) -> float | None:
        """The smallest step in size, in contracts, or `None`."""
    def check_quantity(self, quantity: float) -> None:
        """Raises `ValueError` unless `quantity` is finite and a whole number of
        quantity increments."""
    def notional(self, quantity: float, price: float) -> float:
        """The signed notional of `quantity` contracts at `price`, in the settlement
        asset at the contract's rate."""

class SpotPair:
    """An asset owned outright and the asset it is priced in, such as ``"ETH"`` in
    ``"USDC"``. For currencies settled on a spot date, see the FX products."""

    def __init__(self, base: str, quote: str) -> None: ...
    @property
    def base(self) -> str:
        """The asset held."""
    @property
    def quote(self) -> str:
        """The asset it is priced in."""

class CryptoOption:
    """Linear BTC or ETH call or put. The index ends in BTC/USD or ETH/USD.
    Times require a time zone. Fees and settlement use the declared cash asset.
    Each USD point pays one cash unit per underlying unit."""

    def __init__(
        self,
        underlying: str,
        *,
        strike: float,
        kind: OptionKind | str,
        trading_cutoff: datetime.datetime,
        expiry: datetime.datetime,
        index: str,
        premium_currency: str,
        settlement_currency: str,
        cash_asset: str,
        multiplier: float = 1.0,
    ) -> None: ...
    @property
    def underlying(self) -> str:
        """Underlying coin."""
    @property
    def strike(self) -> float:
        """Strike in USD per unit."""
    @property
    def kind(self) -> OptionKind:
        """Call or put."""
    @property
    def multiplier(self) -> float:
        """Units per contract."""
    @property
    def expiry(self) -> datetime.datetime:
        """Expiry instant."""
    @property
    def trading_cutoff(self) -> datetime.datetime:
        """Last permitted fill time."""
    @property
    def index(self) -> str:
        """Reference index."""
    @property
    def premium_currency(self) -> str:
        """Premium asset."""
    @property
    def settlement_currency(self) -> str:
        """Cash asset for fees and settlement."""

class CryptoOptionLedger:
    """Apply events in time order. Identical replays have no effect."""

    def __init__(self, contract: CryptoOption) -> None: ...
    @property
    def quantity(self) -> float:
        """Signed contracts open."""
    def value(self, mark: float) -> float:
        """Signed value at a mark per underlying unit."""
    def cash(self, currency: str) -> float:
        """Net receipts in one currency, realised P&L when flat."""
    def fill(self, id: str, time: datetime.datetime, *, quantity: float, price: float, fee: float) -> None:
        """Buy with positive quantity. Price is premium per unit, fee is total paid."""
    def settle(self, id: str, time: datetime.datetime, *, quantity: float, final_index: float | None) -> None:
        """Offset the whole holding using the final index at or after expiry."""
    def records(self) -> Records:
        """Event id, time, kind, currency and signed amount for each entry."""

class ListedOption:
    """A cash-settled `kind` (`call` or `put`) that expires at an instant.

    `expiry` is a time with a time zone, as the venue states it, so the option
    keeps its value through its last day. `strike`, premiums and settlement are
    in `quote`, per unit of the underlying, and `multiplier` is units of the
    underlying per contract. For an option that expires on a date, see
    `equity_option`."""

    def __init__(
        self,
        underlying: str,
        *,
        quote: str,
        strike: float,
        expiry: datetime.datetime,
        kind: OptionKind | str,
        multiplier: float = 1.0,
    ) -> None: ...
    @property
    def underlying(self) -> str:
        """What the option is on."""
    @property
    def quote(self) -> str:
        """The asset the strike, premiums and settlement are in."""
    @property
    def strike(self) -> float:
        """The strike, per unit of the underlying."""
    @property
    def expiry(self) -> datetime.datetime:
        """The instant it expires, in UTC."""
    @property
    def kind(self) -> OptionKind:
        """Call or put."""
    @property
    def multiplier(self) -> float:
        """Units of the underlying per contract."""
    def expiry_years(self, at: datetime.datetime) -> float:
        """Years of 365 days from `at` to expiry: zero at expiry, negative after."""
    def model_price(self, market: OptionMarket, at: datetime.datetime) -> float:
        """The Black-76 value of a European option at `at`, per unit of the
        underlying: the intrinsic value at expiry. Raises `ValueError` after
        expiry."""
    def delta(self, market: OptionMarket, at: datetime.datetime) -> float:
        """The change in `model_price` per unit change in the forward. At expiry it is
        the payoff's slope on the side the forward is on. Raises `ValueError` after
        expiry."""
    def notional(self, quantity: float, price: float) -> float:
        """The signed value of `quantity` contracts at `price`, in the quote asset."""

class OptionMarket:
    """The market an option's model value is read from, observed at `time`.

    `forward` is the underlying's forward price for the option's expiry, and at
    expiry the price it settles against. `vol` is lognormal, a decimal per year
    of 365 days, and is not read at expiry. `discount` is the factor to the
    option's payment. The time needs a time zone."""

    def __init__(
        self,
        time: datetime.datetime,
        forward: float,
        vol: float,
        *,
        discount: float = 1.0,
    ) -> None: ...

class OptionQuoteConvention:
    """What an option quote states: a lognormal ``Vol``, a decimal per year of
    365 days, or a ``Premium`` in the quote asset per unit of the underlying."""

    Vol: OptionQuoteConvention
    Premium: OptionQuoteConvention

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["OptionQuoteConvention"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "OptionQuoteConvention":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class SmileDynamics:
    """What a smile does when spot moves: each strike keeps its volatility
    (``StickyStrike``), or each delta does (``StickyDelta``)."""

    StickyStrike: SmileDynamics
    StickyDelta: SmileDynamics

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["SmileDynamics"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "SmileDynamics":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class SviParameters:
    """Raw SVI parameters of one expiry's total variance in log-moneyness
    `k = ln(strike / forward)`:
    `a + b * (rho * (k - m) + sqrt((k - m)**2 + sigma**2))`.

    Raises `ValueError` unless `b >= 0`, `|rho| < 1`, `sigma > 0` and the least
    total variance is positive. Arbitrage is reported by the surface and not
    refused here."""

    def __init__(
        self,
        a: float,
        b: float,
        rho: float,
        m: float,
        sigma: float,
    ) -> None: ...
    @property
    def a(self) -> float:
        """The level."""
    @property
    def b(self) -> float:
        """The average wing slope."""
    @property
    def rho(self) -> float:
        """The tilt."""
    @property
    def m(self) -> float:
        """The centre, in log-moneyness."""
    @property
    def sigma(self) -> float:
        """The width of the bend at the centre."""
    def least_variance(self) -> float:
        """The smallest total variance on the smile."""
    def total_variance(self, k: float) -> float:
        """Total variance at log-moneyness `k`."""
    def butterfly(self, k: float) -> float:
        """Gatheral's `g` at log-moneyness `k`: the implied density is negative
        where it is."""

class ListedVolSlice:
    """One expiry's smile and the market it was read from.

    `svi` is total variance from `time`, when the quotes were observed, to
    `expiry`. `forward` is the underlying's forward price for the expiry and
    `discount` the factor from `time` to the payment. `quote_convention` records
    what the quotes stated. Both times need a time zone."""

    def __init__(
        self,
        expiry: datetime.datetime,
        time: datetime.datetime,
        forward: float,
        svi: SviParameters,
        *,
        discount: float = 1.0,
        quote_convention: OptionQuoteConvention | str = "vol",
    ) -> None: ...
    @property
    def expiry(self) -> datetime.datetime:
        """The instant the options expire, in UTC."""
    @property
    def time(self) -> datetime.datetime:
        """When the quotes were observed, in UTC."""
    @property
    def forward(self) -> float:
        """The forward price for the expiry."""
    @property
    def discount(self) -> float:
        """The discount factor from `time` to the payment."""
    @property
    def quote_convention(self) -> OptionQuoteConvention:
        """What the quotes behind the smile stated."""
    @property
    def svi(self) -> SviParameters:
        """The smile."""

class ListedVolSurface:
    """The volatility surface of one underlying's listed options, from one
    `ListedVolSlice` per expiry.

    It is read as of `time`, the latest observation. At fixed log-moneyness,
    total variance is linear in time between expiries and volatility is flat
    beyond them; wings are linear in total variance. A delta is named `"25P"`,
    `"ATM"` (the delta-neutral straddle) or `"25C"`, under `delta_convention`,
    which must be a forward delta. Every `expiry` is a time with a time zone."""

    def __init__(
        self,
        underlying: str,
        slices: list[ListedVolSlice],
        *,
        quote: str,
        delta_convention: DeltaConvention | str = "forward",
    ) -> None: ...
    @property
    def underlying(self) -> str:
        """What the options are on."""
    @property
    def quote(self) -> str:
        """The asset strikes and premiums are in."""
    @property
    def delta_convention(self) -> DeltaConvention:
        """The convention deltas are read under."""
    @property
    def time(self) -> datetime.datetime:
        """The latest observation, in UTC, which the surface is read as of."""
    @property
    def slices(self) -> list[ListedVolSlice]:
        """The smiles, earliest expiry first."""
    def forward(self, expiry: datetime.datetime) -> float:
        """The forward price for `expiry`."""
    def discount(self, expiry: datetime.datetime) -> float:
        """The discount factor from the surface's time to `expiry`."""
    def vol(self, strike: float, expiry: datetime.datetime) -> float:
        """The lognormal volatility at `strike` for `expiry`, listed or not."""
    def strike_at(self, quote: str, expiry: datetime.datetime) -> float:
        """The strike the market names `quote`. Where a premium-adjusted call
        delta has two strikes, the higher."""
    def vol_at(self, quote: str, expiry: datetime.datetime) -> float:
        """The volatility at the strike the market names `quote`."""
    def risk_reversal(self, delta: float, expiry: datetime.datetime) -> float:
        """The call volatility less the put volatility at the unsigned `delta`, a
        decimal such as `0.25`."""
    def butterfly(self, delta: float, expiry: datetime.datetime) -> float:
        """The average of the call and put volatilities at the unsigned `delta`,
        less the delta-neutral volatility."""
    def distribution(self, expiry: datetime.datetime) -> PriceDistribution:
        """The distribution of the underlying's price at `expiry`, listed or not,
        as the surface's option prices imply it. It carries a risk premium and is
        not a forecast."""
    def vol_records(
        self,
        strikes: list[float] | None = None,
        expiries: list[datetime.datetime] | None = None,
    ) -> Records:
        """One row per expiry and strike, listed or not, with the `vol` there: the lines
        of a smile chart or the grid of a surface chart. With no `strikes`, each
        expiry gets its own, two and a half standard deviations either side of its
        `forward`. With no `expiries`, the listed ones."""
    def quantile_records(
        self,
        probabilities: list[float],
        expiries: list[datetime.datetime] | None = None,
    ) -> Records:
        """One row per expiry and probability, with the `price` that has
        `probability` below it: the lines of a fan chart. With no `expiries`, the
        listed ones."""
    def term_structure(self) -> Records:
        """One row per listed expiry, at the strike equal to the forward.
        `forward_vol` covers the time since the expiry before, and is `nan`
        where total variance falls."""
    def arbitrage_records(self) -> Records:
        """One row per no-arbitrage condition the listed smiles fail, at its worst
        point: a `butterfly`, a `wing` past Lee's bound or a `calendar`.
        `amount` is negative. The table is empty when none fails."""
    def with_spot_shock(self, relative: float, dynamics: SmileDynamics | str) -> ListedVolSurface:
        """The surface after spot and every forward move by `relative`, a decimal
        (`0.05` is up 5%), with the smile moving as `dynamics` says."""
    def option_market(self, option: ListedOption, at: datetime.datetime) -> OptionMarket:
        """The market `option` is valued on at `at`: its expiry's forward, the
        volatility at its strike and the discount factor from `at`. Raises
        `ValueError` before the surface's time and after expiry."""
    def greeks(self, option: ListedOption, at: datetime.datetime, dynamics: SmileDynamics | str) -> ListedOptionGreeks:
        """The value and sensitivities of `option` at `at`, by automatic
        differentiation, with the smile moving as `dynamics` says."""

class ListedOptionGreeks:
    """A listed option's value and sensitivities, per unit of the underlying, in
    the quote asset.

    `delta` and `gamma` are against the forward for the option's expiry. For
    spot Greeks, multiply `delta` by `forward / spot` and `gamma` by its square."""
    @property
    def market(self) -> OptionMarket:
        """The market the option was valued on."""
    @property
    def forward(self) -> float:
        """The forward price the option was valued on."""
    @property
    def vol(self) -> float:
        """The volatility the option was valued on."""
    @property
    def discount(self) -> float:
        """The discount factor the option was valued on."""
    @property
    def price(self) -> float:
        """The discounted Black-76 value."""
    @property
    def delta(self) -> float:
        """The change in value per unit move of the forward."""
    @property
    def gamma(self) -> float:
        """The change in `delta` per unit move of the forward."""
    @property
    def vega(self) -> float:
        """The change in value per unit of volatility: divide by 100 for a point."""
    @property
    def theta(self) -> float:
        """The rate the value changes as time passes, per day. Within the last day
        it can exceed the value left."""
    @property
    def rho(self) -> float:
        """The change in value per unit of the zero rate to expiry, with the
        forward held: divide by 10,000 for a basis point."""

class OptionChain:
    """One expiry's quotes and the market they were observed in.

    `quotes` holds `(strike, kind, value)` rows in any order, with `kind` `call`
    or `put` and `value` a volatility or a premium as `quote_convention` says.
    `forward` is the underlying's forward price for the expiry and `discount`
    the factor from `time` to the payment. Both times need a time zone. Build one
    from bids and asks with `prepare_option_chain`."""

    def __init__(
        self,
        expiry: datetime.datetime,
        time: datetime.datetime,
        forward: float,
        quotes: list[tuple[float, OptionKind | str, float]],
        *,
        discount: float = 1.0,
        quote_convention: OptionQuoteConvention | str = "vol",
    ) -> None: ...
    @property
    def forward(self) -> float:
        """The forward price for the expiry."""
    def records(self) -> Records:
        """One row per quote, in the order given: `strike`, `kind`, `value` and
        the `weight` it counts with."""

class ListedVolFit:
    """Raw SVI and constrained SSVI surfaces fitted to the same quotes.

    Raw SVI fits each expiry on its own and can hold arbitrage, which
    `arbitrage_records` reports. SSVI fits all expiries together under bounds
    that rule out butterfly and calendar arbitrage."""
    @property
    def svi(self) -> ListedVolSurface:
        """The raw SVI surface."""
    @property
    def ssvi(self) -> ListedVolSurface:
        """The SSVI surface."""
    @property
    def ssvi_parameters(self) -> tuple[float, float, float]:
        """The `(rho, eta, gamma)` all SSVI expiries share. One expiry does not
        determine `eta` and `gamma` separately."""
    def parameters(self) -> Records:
        """One row per surface (`svi` or `ssvi`) and expiry: the market the smile
        keeps, its SVI parameters, its volatility errors and whether it was
        accepted."""
    def residual_records(self) -> Records:
        """One row per fitted quote: its volatility and premium, and each
        surface's error, model less market."""
    def rejected_records(self) -> Records:
        """One row per quote that was not fitted, and the reason."""
    def arbitrage_records(self) -> Records:
        """One row per no-arbitrage condition that fails, with a `source` of
        `quotes`, `svi` or `ssvi`."""

class OptionSettlement:
    """An expired option paid out. `quantity` is the signed change in size, the
    opposite of the size held, which must all settle. `price` is the cash per
    unit of the underlying, zero for an option that ends worthless. `time` is at
    expiry or after."""

    def __init__(self, time: datetime.datetime, quantity: float, price: float) -> None: ...

class MarkPrice:
    """A price and the time it was observed. The time needs a time zone."""

    def __init__(self, time: datetime.datetime, price: float) -> None: ...

class PositionFill:
    """One execution. `quantity` is signed, positive for a buy. `fee` is the
    amount paid, so a rebate is negative. `base_fee` is a fee taken out of the
    asset traded, for spot: it reduces the holding and is charged at `price`.
    `reference_price` is fair value when it traded; without it the fill's edge
    is unavailable. `sequence` is its place among fills and transfers at one
    time, the lower first; where equal, fills come first."""

    def __init__(
        self,
        time: datetime.datetime,
        quantity: float,
        price: float,
        *,
        fee: float = 0.0,
        base_fee: float = 0.0,
        reference_price: float | None = None,
        sequence: int = 0,
    ) -> None: ...

class PositionTransfer:
    """A position moved between accounts without a trade. `quantity` is signed,
    positive when received. Give both accounts the same `price`.
    `average_entry` comes with a size received; a size sent leaves at the
    position's own average entry. `sequence` is its place among fills and
    transfers at one time, the lower first; where equal, fills come first."""

    def __init__(
        self,
        time: datetime.datetime,
        quantity: float,
        price: float,
        *,
        average_entry: float | None = None,
        sequence: int = 0,
    ) -> None: ...

class FundingPayment:
    """Funding in the settlement asset, positive when received."""

    def __init__(self, time: datetime.datetime, amount: float) -> None: ...
    @property
    def time(self) -> datetime.datetime:
        """When it was paid, in UTC."""
    @property
    def amount(self) -> float:
        """The amount, positive when received."""

class FundingPolicy:
    """How a funding rate follows from a premium. The rules are the caller's.

    Every rate is a decimal per hour, positive when a long position pays.
    Divide a rate quoted for eight hours by eight. With `p` the premium divided
    by `convergence_hours`, the hourly rate is `p` plus `interest_rate - p` held
    within `interest_bound` of zero, then held between `min_rate` and `max_rate`.
    That bound is the clamp some venues call dampening."""

    def __init__(
        self,
        *,
        convergence_hours: float,
        interest_rate: float = 0.0,
        interest_bound: float = 0.0,
        min_rate: float | None = None,
        max_rate: float | None = None,
    ) -> None: ...
    def hourly_rate(self, premium: float) -> float:
        """The hourly rate for `premium`, a decimal of the underlying's price.
        Average the premium first where the rules say so."""

class FundingRate:
    """A funding rate in force from `time` until the next one. `hourly_rate` is a
    decimal per hour, positive when a long position pays, and `price` is the
    underlying's, which turns a size into the amount the rate is charged on."""

    def __init__(self, time: datetime.datetime, hourly_rate: float, price: float) -> None: ...

class FundingIndex:
    """A running total of funding per unit of the underlying in the quote asset,
    or per unit of the quote asset for an inverse perpetual, rising when a long
    position pays. A quanto's payment is this times its conversion rate. Only
    differences are read."""

    def __init__(self, time: datetime.datetime, value: float) -> None: ...

class FundingAccrual:
    """The funding of one position over a window. Amounts are in the settlement
    asset, positive when received."""

    @property
    def settlement(self) -> str:
        """The asset every amount is in."""
    @property
    def opening_accrued(self) -> float:
        """What was accrued and unpaid at the start."""
    @property
    def closing_accrued(self) -> float:
        """What is accrued and unpaid at the end: `opening_accrued` plus the
        amounts in `records` less the payments. It opens the next window."""
    @property
    def payments(self) -> list[FundingPayment]:
        """What was paid, in time order, ready for a `PositionActivity`."""
    def paid(self) -> float:
        """The payments summed."""
    def records(self) -> Records:
        """One row per stretch of time with one size and one rate. `index_change`
        is funding per unit of the underlying, and `start` and `end` are RFC 3339
        text in UTC. Where an index was given, `hourly_rate` and `price` are
        `nan`."""

def funding_premium(impact_bid: float, impact_ask: float, price: float) -> float:
    """How far the prices to trade a set amount are from `price`, the
    underlying's, as a decimal of it. It is positive where `impact_bid` is
    above, negative where `impact_ask` is below, and otherwise zero."""

def accrue_funding(
    activity: PositionActivity,
    start: datetime.datetime,
    end: datetime.datetime,
    *,
    rates: list[FundingRate] | None = None,
    max_rate_age: datetime.timedelta | None = None,
    index: list[FundingIndex] | None = None,
    settlements: list[datetime.datetime] | None = None,
    opening_accrued: float = 0.0,
) -> FundingAccrual:
    """Accrues the funding of a perpetual position from `start`, included, to
    `end`, excluded, on the size held after each fill and transfer.

    Give `rates`, each in force until the next and for at most `max_rate_age`,
    or `index`, with a level wherever a held size changes, is paid or meets an
    end of the window. What has accrued is paid at each of `settlements`.
    `opening_accrued` is the `closing_accrued` of the window before.

    The activity's marks and its own `funding` are not used. Raises `ValueError`
    for an invalid input, and for a rate or level that is missing or too old
    while a size is held. Times need a time zone."""

def periodic_funding(
    activity: PositionActivity,
    rates: list[FundingRate],
    start: datetime.datetime,
    end: datetime.datetime,
    *,
    period_hours: float,
) -> list[FundingPayment]:
    """Funding paid at the time of each of `rates`, for `period_hours`, on the size
    held just before that time, whatever was held earlier. A fill or transfer at
    the same time comes after the payment. Nothing is paid where nothing is held.

    Raises `ValueError` for an invalid input or a rate outside the window."""

class LedgerEvent:
    """One event of a perpetual position, made by one of the static methods.

    `id` is the caller's, unique within the position. Events at one time apply
    in order of `sequence`, lowest first, then in the order given. With a
    `settlement_price`, accrued funding and the P&L of the whole size held, up to
    that price, are paid into cash before the event applies. Sizes are signed,
    positive for a buy or a size received. Times need a time zone."""

    @staticmethod
    def trade(
        id: str,
        time: datetime.datetime,
        quantity: float,
        price: float,
        *,
        fee: float = 0.0,
        settlement_price: float | None = None,
        sequence: int = 0,
    ) -> LedgerEvent:
        """A trade. It may increase, reduce or reverse the position. `fee` is
        positive when paid."""
    @staticmethod
    def liquidation(
        id: str,
        time: datetime.datetime,
        quantity: float,
        price: float,
        *,
        fee: float = 0.0,
        settlement_price: float | None = None,
        sequence: int = 0,
    ) -> LedgerEvent:
        """A forced trade. It must reduce the position, and cannot reverse it.
        `fee` includes any penalty."""
    @staticmethod
    def close(
        id: str,
        time: datetime.datetime,
        price: float,
        *,
        fee: float = 0.0,
        settlement_price: float | None = None,
        sequence: int = 0,
    ) -> LedgerEvent:
        """A trade of the whole size held."""
    @staticmethod
    def transfer(
        id: str,
        time: datetime.datetime,
        quantity: float,
        price: float,
        *,
        average_entry: float | None = None,
        received_settlement_price: float | None = None,
        settlement_price: float | None = None,
        sequence: int = 0,
    ) -> LedgerEvent:
        """A size moved in or out without a trade. It pays no cash, and what is
        unsettled on a size sent leaves with it. A size received needs the
        `average_entry` and `received_settlement_price` that come with it. Use
        one `price` in both accounts."""
    @staticmethod
    def settlement(
        id: str,
        time: datetime.datetime,
        settlement_price: float,
        *,
        sequence: int = 0,
    ) -> LedgerEvent:
        """Accrued funding and P&L paid into cash with no other change."""
    @staticmethod
    def cash(
        id: str,
        time: datetime.datetime,
        amount: float,
        *,
        settlement_price: float | None = None,
        sequence: int = 0,
    ) -> LedgerEvent:
        """Cash paid in, positive, or withdrawn, negative. It is not P&L."""
    @staticmethod
    def funding(
        id: str,
        time: datetime.datetime,
        amount: float,
        *,
        settlement_price: float | None = None,
        sequence: int = 0,
    ) -> LedgerEvent:
        """Funding paid as a stated amount, positive when received, where `replay`
        is given no rates or index. It is refused while no size is held."""
    @staticmethod
    def fee(
        id: str,
        time: datetime.datetime,
        amount: float,
        *,
        settlement_price: float | None = None,
        sequence: int = 0,
    ) -> LedgerEvent:
        """A fee apart from any trade, positive when paid."""
    @staticmethod
    def borrowing(
        id: str,
        time: datetime.datetime,
        amount: float,
        *,
        settlement_price: float | None = None,
        sequence: int = 0,
    ) -> LedgerEvent:
        """Interest on what was borrowed to hold the position, positive when paid."""
    @staticmethod
    def collateral(
        id: str,
        time: datetime.datetime,
        amount: float,
        *,
        settlement_price: float | None = None,
        sequence: int = 0,
    ) -> LedgerEvent:
        """Collateral other than cash moved in, positive, or out, at its value in the
        settlement asset. It changes neither cash nor P&L."""

class PerpetualLedger:
    """One perpetual position's size, prices and cash at one time.

    It opens flat, or with `quantity` and its `average_entry` and
    `settlement_price`. The average entry is what the size was traded at; the
    settlement price is what its P&L was last paid up to. `replay` gives the
    ledger at a later time and leaves this one as it is.

    `contract` is linear, inverse or quanto. An inverse contract's average entry
    and settlement price are harmonic averages, which keep its P&L.

    Amounts are in the contract's settlement asset. Raises `ValueError` for an
    invalid opening balance. `time` needs a time zone."""

    def __init__(
        self,
        contract: LinearPerpetual | InversePerpetual | QuantoPerpetual,
        time: datetime.datetime,
        *,
        quantity: float = 0.0,
        average_entry: float | None = None,
        settlement_price: float | None = None,
        pending_funding: float = 0.0,
        cash: float = 0.0,
    ) -> None: ...

    def replay(
        self,
        events: list[LedgerEvent],
        end: datetime.datetime,
        *,
        rates: list[FundingRate] | None = None,
        max_rate_age: datetime.timedelta | None = None,
        index: list[FundingIndex] | None = None,
    ) -> PerpetualLedger:
        """The ledger at `end`, excluded, after `events` in any order.

        An event already applied, here or in an earlier replay, is ignored. A
        different event with its `id` is refused, and so is a new event before
        this ledger's time.

        Funding accrues on the size held from `rates`, each in force until the
        next and for at most `max_rate_age`, or from `index`, with a level at each
        end and at each event that settles or changes a held size. Without
        either, state funding as events. Raises `ValueError` for an input it
        refuses."""
    @property
    def time(self) -> datetime.datetime:
        """The time the balances are at."""
    @property
    def quantity(self) -> float:
        """The signed size held, positive for long."""
    @property
    def average_entry(self) -> float | None:
        """The average price the size held was traded at. `None` when flat."""
    @property
    def settlement_price(self) -> float | None:
        """The price the P&L of the size held was last paid up to, averaged where
        parts of the size differ. `None` when flat."""
    @property
    def pending_funding(self) -> float:
        """Funding accrued and not yet settled, positive when owed to the position."""
    @property
    def cash(self) -> float:
        """The settled cash."""
    @property
    def trading_settled(self) -> float:
        """Trading P&L paid into cash since the opening, before fees."""
    @property
    def funding_settled(self) -> float:
        """Funding paid into cash since the opening, positive when received."""
    @property
    def fees(self) -> float:
        """Fees since the opening, positive when paid."""
    @property
    def cash_moved(self) -> float:
        """Cash paid in less cash withdrawn since the opening."""
    @property
    def borrowing(self) -> float:
        """Interest paid on borrowing since the opening, positive when paid."""
    @property
    def collateral_moved(self) -> float:
        """The value of collateral other than cash moved in less that moved out since
        the opening. It is no part of `cash`."""
    @property
    def unsettled_transferred(self) -> float:
        """Unsettled P&L that left with transfers since the opening, less what
        arrived with them."""
    @property
    def realised(self) -> float:
        """P&L since the opening on sizes closed by trades, from the average entry
        and before fees. `trading_settled` also counts P&L settled on a size
        still held."""
    def funding_history(self) -> list[FundingPayment]:
        """The funding paid by the events in `records`, one payment per event that
        paid any, in the order they applied."""
    def cumulative_funding(self) -> float:
        """Funding settled and pending together, positive when received."""
    def project_funding(
        self,
        end: datetime.datetime,
        *,
        rates: list[FundingRate] | None = None,
        max_rate_age: datetime.timedelta | None = None,
        index: list[FundingIndex] | None = None,
        payments: list[datetime.datetime] | None = None,
    ) -> FundingAccrual:
        """What the size held would accrue from the ledger's time to `end`, paid at
        each of `payments`, if the size never changed.

        The rates or index are the caller's assumption, given as in `replay`. It
        opens at zero: what is pending now is not in it, and it is in no balance.
        A flat position projects nothing."""
    def unsettled(self, mark: float) -> float:
        """The P&L of the size held from its settlement price to `mark`: what a
        settlement there would pay, funding apart."""
    def unrealised(self, mark: float) -> float:
        """The P&L of the size held from its average entry to `mark`. Part of it may
        be settled already."""
    def equity(self, mark: float) -> float:
        """Cash, accrued funding and unsettled P&L at `mark` together."""
    def records(self) -> Records:
        """One row per event applied, in the order applied. `trading`, `funding` and
        `cash_moved` are paid into cash and `fee` and `borrowing` out of it. `quantity`, the
        prices and `cash` are after the event. `time` is RFC 3339 text in UTC,
        and a price is `nan` when flat."""

class TermEvidence:
    """What one source said a term was, and when it was read. `term` is an argument
    name of `PerpetualDefinition`, and `value` is as the source wrote it, with its
    units. `read_at` needs a time zone."""

    def __init__(
        self,
        term: str,
        value: str,
        source: str,
        read_at: datetime.datetime,
    ) -> None: ...

    @property
    def term(self) -> str:
        """The term's name."""
    @property
    def value(self) -> str:
        """The value as the source wrote it."""
    @property
    def source(self) -> str:
        """Where it was read."""
    @property
    def read_at(self) -> datetime.datetime:
        """When it was read."""

class PerpetualDefinition:
    """What a venue stated about one perpetual, in one risk universe, from
    `effective_from` until a later version or `effective_to`, excluded.

    A term left out, or named in `unresolved` because its sources disagree, is
    refused when it is read: the methods raise `ValueError` and quote the
    `evidence`. No other value is used in its place.

    The contract is linear where it settles in the quote asset, inverse where in
    the underlying, and otherwise a quanto, which needs its `conversion_rate`.
    `multiplier` is units of the underlying per contract, or of the quote asset for
    an inverse one.

    Rates are decimals per hour. `quantity_increment` is zero where there is no
    step, `funding_interval_hours` is zero where funding accrues continuously, and
    `min_rate` and `max_rate` are infinite where there is no cap.
    `trading_calendar` is kept and not interpreted. Times need a time zone."""

    def __init__(
        self,
        venue: str,
        risk_universe: str,
        instrument: str,
        effective_from: datetime.datetime,
        *,
        underlying: str,
        quote: str,
        settlement: str | None = None,
        multiplier: float | None = None,
        conversion_rate: float | None = None,
        quantity_increment: float | None = None,
        index_source: str | None = None,
        mark_source: str | None = None,
        collateral: list[str] | None = None,
        trading_calendar: str | None = None,
        funding_interval_hours: float | None = None,
        convergence_hours: float | None = None,
        interest_rate: float | None = None,
        interest_bound: float | None = None,
        min_rate: float | None = None,
        max_rate: float | None = None,
        effective_to: datetime.datetime | None = None,
        unresolved: list[str] | None = None,
        evidence: list[TermEvidence] | None = None,
    ) -> None: ...

    @property
    def venue(self) -> str:
        """The venue."""
    @property
    def risk_universe(self) -> str:
        """The venue's risk universe."""
    @property
    def instrument(self) -> str:
        """The venue's name for the instrument."""
    @property
    def effective_from(self) -> datetime.datetime:
        """When it takes effect."""
    @property
    def effective_to(self) -> datetime.datetime | None:
        """When it stops, excluded, or `None`."""
    @property
    def unresolved(self) -> list[str]:
        """The terms its sources do not settle."""
    @property
    def evidence(self) -> list[TermEvidence]:
        """What each source said."""
    def contract(self) -> LinearPerpetual | InversePerpetual | QuantoPerpetual:
        """The contract, ready for a position."""
    def funding_policy(self) -> FundingPolicy:
        """The rule that turns a premium into a funding rate."""
    def funding_interval_hours(self) -> float:
        """Hours between funding payments, zero where funding accrues continuously."""
    def index_source(self) -> str:
        """Where the index price comes from."""
    def mark_source(self) -> str:
        """Where the mark price comes from."""
    def collateral(self) -> list[str]:
        """The assets accepted as collateral."""
    def trading_calendar(self) -> str:
        """The hours it trades, as written."""

class PerpetualDefinitions:
    """Every version of a set of perpetual definitions, in any order. Raises
    `ValueError` where two versions of one take effect together."""

    def __init__(self, definitions: list[PerpetualDefinition]) -> None: ...

    def in_force(
        self, venue: str, risk_universe: str, instrument: str, at: datetime.datetime
    ) -> PerpetualDefinition:
        """The version in force at `at`: the latest to have taken effect, unless it
        has ended. Raises `ValueError` where there is none, and never gives a
        later one."""

class PerpetualPrices:
    """Prices of one perpetual at one time, by kind, in its quote asset.

    `index` is what funding and basis are measured from and `spot` the
    underlying's spot price. `last`, `mid`, `impact_bid` and `impact_ask` are the
    contract's. `mark` is the venue's, `settlement` is what a settlement under
    the contract pays up to, and `theoretical` is the caller's fair price. None is
    ever read in place of another. `time` needs a time zone."""

    def __init__(
        self,
        time: datetime.datetime,
        *,
        index: float | None = None,
        spot: float | None = None,
        last: float | None = None,
        mid: float | None = None,
        impact_bid: float | None = None,
        impact_ask: float | None = None,
        mark: float | None = None,
        settlement: float | None = None,
        theoretical: float | None = None,
    ) -> None: ...


class PerpetualValuation:
    """A perpetual position at one set of prices. Amounts are in the settlement
    asset. A figure whose price was not given is `None`."""

    @property
    def quantity(self) -> float:
        """The signed size held."""
    @property
    def notional(self) -> float:
        """The signed notional at the mark."""
    @property
    def unrealised(self) -> float:
        """The mark-to-market P&L from the average entry to the mark. Part of it may
        be settled already."""
    @property
    def unsettled(self) -> float:
        """The P&L from the last settlement price to the mark."""
    @property
    def equity(self) -> float:
        """Cash, accrued funding and unsettled P&L together."""
    @property
    def mark_basis(self) -> float | None:
        """The mark less the index."""
    @property
    def fair_basis(self) -> float | None:
        """The theoretical price less the index."""
    @property
    def premium(self) -> float | None:
        """The premium of the impact prices to spot, a decimal of spot."""
    @property
    def funding_sensitivity(self) -> float | None:
        """The change in funding received over `funding_hours` if the hourly rate
        were one basis point higher, on the notional at the index. It is negative
        for a long position."""
    @property
    def settlement_amount(self) -> float | None:
        """What a settlement at the settlement price would pay, accrued funding
        included."""
    def records(self) -> Records:
        """One row per price given: its `kind`, the `price`, its `basis` to the index
        and the `unrealised` P&L it gives. The basis is `nan` without an index."""

def value_perpetual(
    ledger: PerpetualLedger,
    prices: PerpetualPrices,
    *,
    funding_hours: float,
    max_price_age: datetime.timedelta,
) -> PerpetualValuation:
    """Values the position in `ledger` at `prices`, which may be up to
    `max_price_age` old at the ledger's time. `funding_hours` is how long the
    size is held for in `funding_sensitivity`.

    Raises `ValueError` for a price that is not positive, too old or later than
    the ledger, and for a size held without a mark."""

class TradeAttribution:
    """One perpetual trade's P&L and movements between two times, in the settlement
    asset. `fees` and `borrowing` are positive when paid, and the rest when
    received.

    `closing_cash` is `opening_cash` plus `trading_settled`, `funding_settled` and
    `cash_moved` less `fees` and `borrowing`."""

    @property
    def trade(self) -> str:
        """The caller's name for the trade."""
    @property
    def instrument(self) -> str:
        """The instrument, as the venue's statement names it."""
    @property
    def settlement(self) -> str:
        """The asset every amount is in."""
    @property
    def start(self) -> datetime.datetime:
        """The time it opens at."""
    @property
    def end(self) -> datetime.datetime:
        """The time it closes at."""
    @property
    def quantity(self) -> float:
        """The signed size at the end."""
    @property
    def trading_settled(self) -> float:
        """Trading P&L paid into cash."""
    @property
    def trading_unsettled(self) -> float:
        """Trading P&L earned and not paid: the change in unsettled P&L, with what
        left in transfers added back."""
    @property
    def funding_settled(self) -> float:
        """Funding paid into cash."""
    @property
    def funding_unsettled(self) -> float:
        """The change in funding accrued and not paid."""
    @property
    def pending_funding(self) -> float:
        """Funding accrued and not paid at the end."""
    @property
    def fees(self) -> float:
        """Fees paid."""
    @property
    def borrowing(self) -> float:
        """Interest paid on borrowing."""
    @property
    def cash_moved(self) -> float:
        """Cash paid in less cash withdrawn. It is not P&L."""
    @property
    def collateral_moved(self) -> float:
        """Collateral other than cash moved in less that moved out. It is neither
        P&L nor cash."""
    @property
    def opening_cash(self) -> float:
        """The settled cash at the start."""
    @property
    def closing_cash(self) -> float:
        """The settled cash at the end."""
    def trading(self) -> float:
        """Trading P&L, settled or not, before fees."""
    def funding(self) -> float:
        """Funding, settled or not."""
    def total(self) -> float:
        """The P&L: trading and funding less fees and borrowing."""

def attribute_perpetual(
    trade: str,
    instrument: str,
    opening: PerpetualLedger,
    closing: PerpetualLedger,
    *,
    opening_mark: float | None = None,
    closing_mark: float | None = None,
) -> TradeAttribution:
    """Splits what `trade` earned between two of its ledgers. `closing` is `opening`
    replayed further, and a mark is needed at an end where a size is held.

    Raises `ValueError` where the ledgers are not one trade's or a mark is
    missing."""

class SubaccountStatement:
    """A venue's statement of one subaccount from `start` to `end`.

    `positions` gives the signed size of every instrument held at the end, and one
    left out is taken as flat. An amount left as `None` is one the venue does not
    state, and is not compared. Names and signs are as in `TradeAttribution`.
    Times need a time zone."""

    def __init__(
        self,
        subaccount: str,
        settlement: str,
        start: datetime.datetime,
        end: datetime.datetime,
        *,
        positions: dict[str, float],
        opening_cash: float | None = None,
        trading_settled: float | None = None,
        funding_settled: float | None = None,
        fees: float | None = None,
        borrowing: float | None = None,
        cash_moved: float | None = None,
        collateral_moved: float | None = None,
        closing_cash: float | None = None,
        pending_funding: float | None = None,
    ) -> None: ...


class StatementLine:
    """One figure of a subaccount beside its statement's."""

    @property
    def item(self) -> str:
        """`quantity`, or the name of an amount in `SubaccountStatement`."""
    @property
    def instrument(self) -> str | None:
        """The instrument, for a quantity."""
    @property
    def trades(self) -> float:
        """The trades summed."""
    @property
    def statement(self) -> float | None:
        """The statement's figure, or `None` where it states none."""
    def difference(self) -> float | None:
        """The statement less the trades. `None` where the statement is silent."""

class SubaccountReconciliation:
    """A subaccount's trades beside its statement, with the trades kept."""

    @property
    def subaccount(self) -> str:
        """The subaccount."""
    @property
    def settlement(self) -> str:
        """The asset every amount is in."""
    @property
    def trades(self) -> list[TradeAttribution]:
        """The trades, as given."""
    def differences(self, tolerance: float) -> list[StatementLine]:
        """The lines that differ from the statement by more than `tolerance`, either
        way. A line the statement is silent on is not among them."""
    def records(self) -> Records:
        """One row per line. `difference` is the statement less the trades. It and
        `statement` are `nan` where the statement is silent, and `instrument` is
        empty for an amount."""
    def trade_records(self) -> Records:
        """One row per trade, its P&L in `total` and the parts of it beside the cash
        and collateral moved."""

def reconcile_subaccount(
    trades: list[TradeAttribution], statement: SubaccountStatement
) -> SubaccountReconciliation:
    """Compares the `trades` of one subaccount with its `statement`. Cash that
    belongs to no trade can be held in a ledger that never trades and given as a
    trade of its own.

    Raises `ValueError` for a repeated trade, or one in another asset or over
    another window than the statement."""

class PackageLeg:
    """One contract in a package and how much of it is held. `contract` is a
    `ListedOption`, a `SpotPair` or a perpetual (`LinearPerpetual`, `InversePerpetual` or
    `QuantoPerpetual`), and `quantity` is signed,
    in contracts, positive when bought."""

    def __init__(
        self,
        contract: LinearPerpetual | InversePerpetual | QuantoPerpetual | SpotPair | ListedOption,
        quantity: float,
    ) -> None: ...
    def value(self, price: float) -> float:
        """The leg's signed value at `price` per unit of the underlying, in the
        settlement asset. A perpetual is worth its notional."""
    @property
    def contract(self) -> LinearPerpetual | InversePerpetual | QuantoPerpetual | SpotPair | ListedOption:
        """The contract, to price or replay on its own."""
    @property
    def quantity(self) -> float:
        """The signed quantity held, in contracts."""

class OptionPackage:
    """Options, with any underlying held beside them, traded together.

    The package is worth the sum of its `legs`, and each leg keeps its own
    contract. The static methods build common strategies on a signed `quantity`: a
    negative one is the same strategy sold. The constructor takes any legs with
    at least one option and one settlement asset, on several underlyings too.

    Raises `ValueError` for contracts that do not make the strategy, for a
    quantity that is refused, for legs that settle in different assets, and for an
    inverse or quanto perpetual leg, which a package cannot value as size times price."""

    def __init__(self, legs: list[PackageLeg]) -> None: ...
    @staticmethod
    def straddle(call: ListedOption, put: ListedOption, quantity: float) -> OptionPackage:
        """A call and a put at one strike and expiry, both bought."""
    @staticmethod
    def strangle(put: ListedOption, call: ListedOption, quantity: float) -> OptionPackage:
        """A put and a call at a higher strike, both bought, with one expiry."""
    @staticmethod
    def vertical(bought: ListedOption, sold: ListedOption, quantity: float) -> OptionPackage:
        """`bought` less `sold`: two calls or two puts with one expiry and different
        strikes."""
    @staticmethod
    def calendar(near: ListedOption, far: ListedOption, quantity: float) -> OptionPackage:
        """`far` less `near`: two calls or two puts at one strike, `near` expiring
        first."""
    @staticmethod
    def butterfly(
        lower: ListedOption,
        middle: ListedOption,
        upper: ListedOption,
        quantity: float,
    ) -> OptionPackage:
        """`lower` and `upper` less twice `middle`: three calls or three puts with one
        expiry and rising strikes. The wings may be of different widths."""
    @staticmethod
    def condor(
        lowest: ListedOption,
        lower: ListedOption,
        upper: ListedOption,
        highest: ListedOption,
        quantity: float,
    ) -> OptionPackage:
        """The outer strikes less the inner ones, with one expiry and rising strikes:
        four calls, four puts, or two puts below two calls (an iron condor)."""
    @staticmethod
    def risk_reversal(put: ListedOption, call: ListedOption, quantity: float) -> OptionPackage:
        """`call` less `put`, the call at the higher strike, with one expiry."""
    @staticmethod
    def covered_call(
        underlying: SpotPair | LinearPerpetual,
        call: ListedOption,
        quantity: float,
    ) -> OptionPackage:
        """`quantity` of `call` sold against the same number of units of `underlying`,
        a `SpotPair` or a `LinearPerpetual`, bought."""
    @staticmethod
    def protective_put(
        underlying: SpotPair | LinearPerpetual,
        put: ListedOption,
        quantity: float,
    ) -> OptionPackage:
        """`quantity` of `put` and the same number of units of `underlying`, a
        `SpotPair` or a `LinearPerpetual`, both bought."""
    @staticmethod
    def synthetic_future(call: ListedOption, put: ListedOption, quantity: float) -> OptionPackage:
        """`call` less `put` at one strike and expiry, which pays the underlying less
        the strike."""
    def value(self, prices: list[float]) -> float:
        """The sum of the legs' values at `prices`, one per leg in order, each per
        unit of the underlying. Raises `ValueError` for another number of prices."""
    @property
    def legs(self) -> list[PackageLeg]:
        """The legs, in order."""
    @property
    def settlement(self) -> str:
        """The asset every leg settles in."""
    @property
    def underlyings(self) -> list[str]:
        """What the legs are on, each once, in the order they first appear."""

class LegExecution:
    """What one leg of a package traded at, per unit of the underlying.

    `entry_price` is paid at the first observation. `exit_price` closes a spot or
    perpetual leg at the last expiry on its underlying; an option takes none,
    because it settles. Fees are positive when paid; `exit_fee` is paid at the exit
    or, for an option, at its settlement. `funding` holds the payments on a
    perpetual leg."""

    def __init__(
        self,
        entry_price: float,
        *,
        entry_fee: float = 0.0,
        exit_price: float | None = None,
        exit_fee: float = 0.0,
        funding: list[FundingPayment] | None = None,
    ) -> None: ...

class LegObservation:
    """One leg as observed at one time: its `mark` and, for an option, the `market`
    that explains its moves. The mark of an option at its expiry is the cash per
    unit of the underlying it settles for, which may be zero."""

    def __init__(self, mark: MarkPrice, market: OptionMarket | None = None) -> None: ...

class PackageObservation:
    """A package and its hedges as observed at one time.

    `legs` has one entry per leg in the package's order, `None` once a leg has
    expired. `hedge_marks` has one per hedge in the order the hedges are given,
    needed where a hedge is held or trades. `financing_rate` is the simple rate
    per year of 365 days that cash earns, or owed cash pays, until the next
    observation. The time needs a time zone."""

    def __init__(
        self,
        time: datetime.datetime,
        legs: list[LegObservation | None],
        hedge_marks: list[MarkPrice | None],
        *,
        financing_rate: float = 0.0,
    ) -> None: ...

class PerpetualHedge:
    """The perpetual that hedges one underlying of a package. It starts flat.

    `events` may come in any order, and one given twice applies once. Each trade
    needs an observation at its time. One `LedgerEvent.close` at the last expiry
    on the underlying closes the hedge. Margin rates are decimals of the hedge's
    notional at its mark, and are the caller's.

    Funding accrues from `rates`, each in force until the next and for at most
    `max_rate_age`, or from `index`, with a level at every observation where a
    size is held. Without either, state funding as events."""

    def __init__(
        self,
        contract: LinearPerpetual,
        events: list[LedgerEvent],
        *,
        initial_margin_rate: float,
        maintenance_margin_rate: float,
        rates: list[FundingRate] | None = None,
        max_rate_age: datetime.timedelta | None = None,
        index: list[FundingIndex] | None = None,
    ) -> None: ...

class HedgeAttribution:
    """A P&L by cause. The eight amounts sum to `total`."""

    def total(self) -> float:
        """The eight amounts summed."""
    @property
    def execution(self) -> float:
        """What trades cost against the mark at their time, and every fee. Negative
        when it costs."""
    @property
    def financing(self) -> float:
        """Interest on cash, and the change in the options' discount factors."""
    @property
    def gamma(self) -> float:
        """The options' second-order move with their forwards."""
    @property
    def delta(self) -> float:
        """The options' first-order move with their forwards, and the whole price move
        of the hedge and of any spot or perpetual leg."""
    @property
    def theta(self) -> float:
        """Time passing, with the forwards and volatilities held."""
    @property
    def residual(self) -> float:
        """The rest: cross effects, terms beyond second order, and what option marks
        did beyond the model."""
    @property
    def volatility(self) -> float:
        """The options' move with their volatilities, to second order."""
    @property
    def funding(self) -> float:
        """Funding of the hedge and of any perpetual leg, positive when received."""

class HedgePnl:
    """One hedge over the whole replay."""

    @property
    def underlying(self) -> str:
        """The underlying."""
    @property
    def pnl(self) -> float:
        """Its P&L, without cash paid in or withdrawn."""
    @property
    def closed_at(self) -> datetime.datetime | None:
        """When it was closed at expiry. `None` if it was flat by then, or the replay
        ended before."""
    @property
    def ledger(self) -> PerpetualLedger:
        """Its balances at the end, and every event applied."""

class DeltaHedgeReport:
    """A package and its hedges replayed. Amounts are in `settlement`."""

    def total(self) -> float:
        """The P&L of the package and its hedges, interest included. It is the
        periods' P&L summed, and the legs', the hedges' and `interest` summed."""
    def attribution(self) -> HedgeAttribution:
        """The whole P&L by cause: `delta`, `gamma`, `theta`, `volatility`,
        `financing`, `funding`, `execution` and `residual`, which sum to `total`."""
    def hedge(self, underlying: str) -> HedgePnl | None:
        """The hedge on `underlying`, or `None` where there is none."""
    def records(self) -> Records:
        """One row per period and underlying, in order of time: the `hedge_quantity`
        held, the `pnl` from marks and cash, and the eight causes that sum to it.
        A trade belongs to the period that starts at its observation. Times are
        RFC 3339 text in UTC."""
    def leg_records(self) -> Records:
        """One row per leg: `entry_cash`, `exit_cash`, `funding` and `closing_value`
        less `fees` give its `pnl`. Cash is positive when received, and a perpetual
        pays none on entry."""
    def rebalance_records(self) -> Records:
        """One row per hedge trade: the size before and after, the `package_delta` and
        the `net_delta` it leaves, in units of the underlying, and the initial and
        maintenance margin before and after it, with their change. `time` is
        RFC 3339 text in UTC."""
    @property
    def interest(self) -> float:
        """Interest on the cash of the legs and hedges."""
    @property
    def settlement(self) -> str:
        """The asset every amount is in."""

def replay_delta_hedge(
    package: OptionPackage,
    executions: list[LegExecution],
    hedges: list[PerpetualHedge],
    observations: list[PackageObservation],
    end: datetime.datetime,
    *,
    max_mark_age: datetime.timedelta,
) -> DeltaHedgeReport:
    """Replays `package` and its perpetual `hedges` from the first of `observations`,
    included, to `end`, excluded, and splits the P&L by cause.

    `executions` has one entry per leg, in the package's order. Each hedge is on
    a different underlying that the package holds. An option settles at the mark
    observed at its expiry, so every expiry and every hedge trade needs an
    observation at its time. End the replay after the last expiry for the hedge
    to be closed, or at the last observation while legs are held. A mark or
    option market may be up to `max_mark_age` old and may not come after its
    observation.

    Raises `ValueError` for an input that is invalid or missing, and for a hedge
    that is not closed once at expiry. Times need a time zone."""
class MarginVolShock:
    """Which way a `MarginScenario` moves volatility: `Up`, `Static` or `Down`."""

    Up: MarginVolShock
    Static: MarginVolShock
    Down: MarginVolShock

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["MarginVolShock"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "MarginVolShock":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class MarginRate:
    """A rate or factor that differs between initial and maintenance margin."""

    def __init__(
        self,
        *,
        initial: float,
        maintenance: float,
    ) -> None: ...

class MarginScenario:
    """One joint shock. `spot_shock` is the relative move of spot and every
    forward, `vol_shock` is a `MarginVolShock`, and the P&L is multiplied by
    `dampening`."""

    def __init__(
        self,
        spot_shock: float,
        vol_shock: MarginVolShock | str,
        *,
        dampening: float = 1.0,
    ) -> None: ...
    @staticmethod
    def grid(spot_step: float, steps: int) -> list[MarginScenario]:
        """A grid of `steps` spot moves of `spot_step` each way, from the highest
        down, undampened. Volatility goes up, stays and goes down at every spot
        but the two outermost, where it only goes up."""
    @property
    def spot_shock(self) -> float:
        """The relative move of spot and every forward."""
    @property
    def vol_shock(self) -> MarginVolShock:
        """The move of volatility."""
    @property
    def dampening(self) -> float:
        """What the P&L is multiplied by."""

class VolShockRules:
    """How far volatility moves in an up or down scenario, by expiry.

    Volatility is multiplied by `1 + up * m` or `1 - down * m`, with `m` the
    ratio of 30 days to the days left, no fewer than `min_days`, raised to
    `short_term_power` at 30 days or less and `long_term_power` beyond. The
    result is held at or above `min_vol_up` or `min_vol_down`, and a floor of
    zero is none. With a floor on down shocks, one of a volatility already below
    it raises the volatility, which can hide the loss on a long option."""

    def __init__(
        self,
        *,
        up: float,
        down: float,
        short_term_power: float,
        long_term_power: float,
        min_days: float,
        min_vol_up: float,
        min_vol_down: float,
    ) -> None: ...

class SkewRules:
    """How far a smile tilts, widens or narrows.

    A strike's volatility is multiplied by one plus or minus a move that is
    linear in `ln(strike / forward)` up to a cap, or in its size when the smile
    widens or narrows. With `t` the years left, a cap is `cap + slope * sqrt(t)`,
    reached at `max(min_width, width_scale * sqrt(t) * (width_vol +
    width_vol_slope * sqrt(t)))`. The loss is multiplied by `dampening`, and zero
    switches it off."""

    def __init__(
        self,
        *,
        linear_cap: float,
        linear_cap_slope: float,
        abs_cap: float,
        abs_cap_slope: float,
        min_width: float,
        width_scale: float,
        width_vol: float,
        width_vol_slope: float = 0.0,
        dampening: float = 1.0,
    ) -> None: ...

class ForwardRules:
    """How far each expiry's forward moves against the account: `up`, and `down` as
    a negative number, both relative. The loss is weighted by `add_factor` plus
    `mult_factor` per year left."""

    def __init__(
        self,
        *,
        up: float,
        down: float,
        add_factor: float,
        mult_factor: float,
    ) -> None: ...

class OptionDiscountRules:
    """How a shocked expiry's net value is marked down when positive and up when
    negative.

    With `r` the rate in the option's discount factor, no lower than zero, and
    `t` the years left, a positive value is multiplied by
    `long_factor * exp(-(r * long_rate_factor + long_rate) * t)`. A negative one
    is multiplied by `short_factor * exp((r * short_rate_factor + short_rate) * t)`,
    or by `exp(r * t)` where that is lower."""

    def __init__(
        self,
        *,
        long_factor: float,
        long_rate: float,
        short_factor: float,
        short_rate: float,
        long_rate_factor: float = 0.0,
        short_rate_factor: float = 0.0,
    ) -> None: ...

class UnderlyingMarginRules:
    """The margin rules of one underlying.

    `scenarios` holds the regular and tail shocks alike. `loss_factor` multiplies
    the worst loss. `perpetual_rate` is charged on a perpetual's size and
    `short_option_rate` on each strike's net short size, both as decimals of
    spot. Calls and puts at one strike and expiry net. Each perpetual line is
    charged on its own, so give one line per contract to net a long and a short."""

    def __init__(
        self,
        *,
        scenarios: list[MarginScenario],
        vol_shock: VolShockRules,
        skew: SkewRules,
        forward: ForwardRules,
        discount: OptionDiscountRules,
        loss_factor: MarginRate,
        perpetual_rate: MarginRate,
        short_option_rate: MarginRate,
    ) -> None: ...

class AccountMarginRules:
    """The rules on feeds and the cash asset. They add to initial margin only.

    A size read from a feed with a confidence below `confidence_threshold` is
    charged `confidence_scale` of its value at spot, times one less the
    confidence. The loss factor rises by `peg_factor` per unit the cash price is
    below `peg_threshold`."""

    def __init__(
        self,
        *,
        confidence_threshold: float,
        confidence_scale: float,
        peg_threshold: float,
        peg_factor: float,
    ) -> None: ...

class MarginOption:
    """A `ListedOption` held in a `MarginBucket`, and its market.

    `quantity` is signed contracts, positive for long. `forward` and `discount`
    are for its expiry, and options of one expiry share them. `vol` is the
    lognormal volatility at its strike. `confidence` is the lower, zero to one,
    of its forward and volatility feeds."""

    def __init__(
        self,
        label: str,
        contract: ListedOption,
        quantity: float,
        *,
        forward: float,
        vol: float,
        discount: float,
        confidence: float = 1.0,
    ) -> None: ...

class MarginPerpetual:
    """A `LinearPerpetual` held in a `MarginBucket`.

    `quantity` is signed contracts, positive for long, and `price` is the mark.
    `unsettled` is P&L and funding not yet paid into cash, positive when owed to
    the account."""

    def __init__(
        self,
        label: str,
        contract: LinearPerpetual,
        quantity: float,
        *,
        price: float,
        unsettled: float = 0.0,
    ) -> None: ...

class MarginCollateral:
    """An asset held as collateral, or borrowed where `quantity` is negative, other
    than the cash asset.

    `haircut` is the part of the value not credited when held, or added to the
    requirement when borrowed. `confidence`, zero to one, is of its price feed."""

    def __init__(
        self,
        asset: str,
        quantity: float,
        *,
        price: float,
        haircut: MarginRate,
        confidence: float = 1.0,
    ) -> None: ...

class MarginBucket:
    """The positions on one underlying, which offset one another.

    `collateral` here tracks the underlying and is shocked with it. The
    confidences, zero to one, are of the spot and perpetual feeds, and the
    perpetual's is read for options too."""

    def __init__(
        self,
        underlying: str,
        *,
        spot: float,
        rules: UnderlyingMarginRules,
        options: list[MarginOption] | None = None,
        perpetuals: list[MarginPerpetual] | None = None,
        collateral: list[MarginCollateral] | None = None,
        spot_confidence: float = 1.0,
        perpetual_confidence: float = 1.0,
    ) -> None: ...

class MarginAccount:
    """Everything margined together.

    `settlement` is the cash asset, which every contract is quoted in, `cash` its
    balance and `cash_price` its price, one at its peg. `collateral` here offsets
    no position: it takes its haircut and no shock."""

    def __init__(
        self,
        settlement: str,
        *,
        rules: AccountMarginRules,
        buckets: list[MarginBucket],
        cash: float = 0.0,
        cash_price: float = 1.0,
        collateral: list[MarginCollateral] | None = None,
    ) -> None: ...

class PortfolioMargin:
    """The margin of an account at one time. Both margin figures are the account's
    value less a requirement, so they are positive while it is covered."""

    @property
    def settlement(self) -> str:
        """The asset every amount is in."""
    @property
    def mark_to_market(self) -> float:
        """The value of the account before any requirement."""
    @property
    def initial_margin(self) -> float:
        """Mark-to-market value less the initial requirement."""
    @property
    def maintenance_margin(self) -> float:
        """Mark-to-market value less the maintenance requirement."""
    def records(self) -> Records:
        """The addends, one row each, with `underlying` blank for the whole
        account. `initial` and `maintenance` sum to the two margin figures."""
    def scenario_records(self) -> Records:
        """Every shock and its P&L, before the loss factor. `shock` is the
        scenario's number from one, `skew` or `forward`, and the last two move
        each expiry its own way, so their other columns are `nan` or blank."""
    def position_records(self) -> Records:
        """Each position in a bucket: its value, its P&L in the bucket's worst
        shock, its worst loss held alone, and its share of those losses."""
    def bucket_records(self) -> Records:
        """Each bucket's worst loss, the shock that gave it, what netting removed
        and how concentrated its standalone losses are: the sum of their squared
        shares, which is one for a single position."""

class UnderlyingStress:
    """A joint move of one underlying, for `stress_margin_account`.

    `spot_shock` moves spot, forwards, perpetuals and collateral, and
    `vol_shock` every volatility. `perpetual_basis` and `collateral_basis` are
    further moves of those prices, which break their hedge. All are relative."""

    def __init__(
        self,
        underlying: str,
        *,
        spot_shock: float = 0.0,
        vol_shock: float = 0.0,
        perpetual_basis: float = 0.0,
        collateral_basis: float = 0.0,
    ) -> None: ...

class CloseoutAssumption:
    """What it is assumed to cost to trade out of one underlying, for
    `closeout_cost`.

    `price_spread` is the cost of trading a perpetual or collateral, as a
    decimal of price, and `vol_spread` of an option, in volatility. The depths
    are the units of the underlying one position trades at that cost. A larger
    one costs in proportion to its size over the depth."""

    def __init__(
        self,
        underlying: str,
        *,
        price_spread: float,
        vol_spread: float,
        linear_depth: float,
        option_depth: float,
    ) -> None: ...

class MarginStress:
    """The outcome of a supplementary stress. It is not margin."""

    @property
    def settlement(self) -> str:
        """The asset every amount is in."""
    @property
    def mark_to_market(self) -> float:
        """The value of the account before the stress."""
    def total(self) -> float:
        """The P&L summed."""
    def stressed_value(self) -> float:
        """The value of the account after the stress."""
    def records(self) -> Records:
        """One row per position, with `underlying` blank outside a bucket."""

def portfolio_margin(account: MarginAccount, *, as_of: datetime.datetime) -> PortfolioMargin:
    """The margin of `account` at `as_of`, a time with a time zone, from which
    every option's time left runs.

    Each underlying's positions net within its own bucket. Its worst loss is the
    lowest of the scenario grid, the skew loss and the forward loss. Losses are
    summed over buckets, so a gain in one never offsets another. Low confidence
    and a cash asset below its peg add to initial margin only.

    Raises `ValueError` for a number outside its range, a contract in the wrong
    bucket or cash asset, options of one expiry that disagree on its forward or
    discount, or an option that has expired."""

def stress_margin_account(
    account: MarginAccount, moves: list[UnderlyingStress], *, as_of: datetime.datetime
) -> MarginStress:
    """Every position's P&L under the caller's own joint moves, in full, with no
    dampening or venue factor. It is not part of the margin.

    Use it for moves the margin does not hold: underlyings falling together by
    different amounts, or a perpetual or collateral token parting from the
    underlying it hedges. A name moves its bucket and any other collateral of the
    same name; what is not named stays. Raises `ValueError` as `portfolio_margin`
    does, and for a move given twice or on something the account does not hold."""

def closeout_cost(
    account: MarginAccount, assumptions: list[CloseoutAssumption], *, as_of: datetime.datetime
) -> MarginStress:
    """The cost of trading out of every position in the buckets named, at today's
    prices, as a negative P&L. It is not part of the margin.

    An option is sold at a volatility `vol_spread` lower, or bought back at one
    that much higher. Raises `ValueError` as `portfolio_margin` does, and for an
    assumption given twice, negative, with no depth, or on an underlying with no
    bucket."""

class ShortOptionRules:
    """The charge on a short option, before its value.

    With `otm` how far the option is out of the money, a call's initial charge is
    `max(call_spot * spot - otm, call_floor * spot)` and a put's is
    `max(put_spot * spot - otm, put_strike * strike)`. The maintenance charge is
    `call_spot * spot` for a call, and the lower of `put_spot * spot` and
    `put_strike * strike` for a put. `uncovered_call` is charged on the forward,
    for each call sold beyond those bought in one expiry, where the expiry is
    margined on its payoff."""

    def __init__(
        self,
        *,
        call_spot: MarginRate,
        call_floor: float,
        put_spot: MarginRate,
        put_strike: MarginRate,
        uncovered_call: MarginRate,
    ) -> None: ...

class StandardMarketRules:
    """What one market is charged. `perpetual_rate` is on a perpetual's size, as a
    decimal of spot. A kind of contract with no rules is not listed."""

    def __init__(
        self,
        underlying: str,
        *,
        perpetual_rate: MarginRate | None = None,
        short_options: ShortOptionRules | None = None,
    ) -> None: ...

class CollateralRule:
    """An asset that counts as collateral. `haircut` is the part of its value not
    credited when held, and `borrow_haircut` the part charged on top of its value
    when borrowed. Without the second it cannot be borrowed."""

    def __init__(
        self,
        asset: str,
        *,
        haircut: MarginRate,
        borrow_haircut: MarginRate | None = None,
    ) -> None: ...

class StandardMarginRules:
    """The standard margin rules of one manager: the markets it lists, the assets
    that count as collateral other than the cash asset, and the charges for low
    confidence and a cash asset below its peg.

    A feed at or below the threshold in `contingency` is charged for. The peg
    charge is `peg_factor` times the shortfall, on size at spot."""

    def __init__(
        self,
        *,
        markets: list[StandardMarketRules],
        contingency: AccountMarginRules,
        collateral: list[CollateralRule] | None = None,
    ) -> None: ...

class MarginManager:
    """One way of margining an account within a `RiskUniverse`. No other manager in
    any universe shares its `id`. Leave `rules` out where it margins another way,
    such as by portfolio."""

    def __init__(
        self,
        id: str,
        rules: StandardMarginRules | None = None,
    ) -> None: ...
    @property
    def id(self) -> str:
        """Its id."""
    @property
    def rules(self) -> StandardMarginRules | None:
        """Its standard margin rules, or `None` where it margins another way."""

class RiskUniverse:
    """Markets and collateral kept apart from every other universe's. `settlement`
    is its cash asset."""

    def __init__(
        self,
        name: str,
        *,
        settlement: str,
        managers: list[MarginManager],
    ) -> None: ...
    @property
    def name(self) -> str:
        """Its name."""
    @property
    def settlement(self) -> str:
        """Its cash asset."""

class CollateralBalance:
    """A balance of an asset other than the cash asset, negative when borrowed.
    `price` is of one unit, in the cash asset, and `confidence`, zero to one, is
    of its feed."""

    def __init__(
        self,
        asset: str,
        quantity: float,
        *,
        price: float,
        confidence: float = 1.0,
    ) -> None: ...

class OpenOrder:
    """An open limit order, as the part not yet filled. `position` is what it
    trades, a `MarginOption` or a `MarginPerpetual` with nothing unsettled, whose
    quantity is the order's, positive to buy. `price` is the limit price of one
    unit of the underlying."""

    def __init__(
        self,
        position: MarginOption | MarginPerpetual,
        price: float,
    ) -> None: ...

class StandardMarket:
    """The positions and open orders on one underlying. Lines of one option net, and
    so do perpetuals. Every charge is on `spot`. The confidences, zero to one, are
    of the spot and perpetual feeds."""

    def __init__(
        self,
        underlying: str,
        *,
        spot: float,
        options: list[MarginOption] | None = None,
        perpetuals: list[MarginPerpetual] | None = None,
        orders: list[OpenOrder] | None = None,
        spot_confidence: float = 1.0,
        perpetual_confidence: float = 1.0,
    ) -> None: ...

class StandardMarginAccount:
    """An account under one manager, named by its id. `cash` is the balance of the
    universe's cash asset, negative when borrowed, and `cash_price` its price,
    one at its peg."""

    def __init__(
        self,
        manager: str,
        *,
        cash: float = 0.0,
        cash_price: float = 1.0,
        collateral: list[CollateralBalance] | None = None,
        markets: list[StandardMarket] | None = None,
    ) -> None: ...

class StandardMargin:
    """The standard margin of an account at one time. Both margin figures are what
    is left after a requirement, so they are positive while it is covered."""

    @property
    def universe(self) -> str:
        """The risk universe the account's manager belongs to."""
    @property
    def settlement(self) -> str:
        """The asset every amount is in."""
    @property
    def mark_to_market(self) -> float:
        """The value of the account before any haircut or requirement."""
    @property
    def initial_margin(self) -> float:
        """What is left after the initial requirement, before open orders."""
    @property
    def maintenance_margin(self) -> float:
        """What is left after the maintenance requirement."""
    @property
    def open_orders_margin(self) -> float:
        """What open orders take from initial margin, zero or negative."""
    @property
    def gross_notional(self) -> float:
        """Net perpetuals and options, long and short alike, at spot."""
    def available_funds(self) -> float:
        """Initial margin after open orders. New risk needs it to be positive."""
    def leverage(self) -> float | None:
        """Gross notional over the account's value, or `None` where the account is
        worth nothing or less."""
    def records(self) -> Records:
        """The addends, one row each, with `underlying` blank for the whole account.
        `initial` and `maintenance` sum to the two margin figures.

        `depeg` and `low_confidence` rows are there only when charged, and add to
        initial margin alone. An `expiry_offset` row gives back what an expiry's
        options are charged beyond the most they can lose."""
    def order_records(self) -> Records:
        """Every open order. `fills` is one where it fills in the combination that
        takes the most from initial margin, and zero where it does not."""
    def capacity_records(self) -> Records:
        """Units of each perpetual that can still be bought and sold at its mark
        price before available funds run out, open orders and closing trades
        counted and fees not. Each is on its own: using one uses up the others."""

def resolve_margin_manager(
    universes: list[RiskUniverse],
    manager: str,
) -> tuple[RiskUniverse, MarginManager]:
    """The universe and manager with the id `manager`. Raises `ValueError` unless
    exactly one has it."""

def standard_margin(
    account: StandardMarginAccount,
    universes: list[RiskUniverse],
    *,
    as_of: datetime.datetime,
) -> StandardMargin:
    """The standard margin of `account` at `as_of`, a time with a time zone, from
    which every option's time left runs. `universes` are those in force then.

    The account's manager settles the cash asset, the markets it may hold and the
    collateral that counts. Each position is charged on its own, with offsets
    only between options of one expiry. Low confidence, a cash asset below its
    peg and open orders add to the initial requirement only.

    Raises `ValueError` for an account whose manager is not in one universe or has
    no standard rules, a market, contract or borrowed asset the manager does not
    list, a number outside its range, a contract in the wrong market or cash
    asset, options that disagree on their forward, discount or volatility, an
    option that has expired, or more than 16 orders on one expiry's options."""

class FeePayment:
    """A fee charged on a position apart from any fill, such as a liquidation
    penalty, in the settlement asset. `amount` is positive when paid."""

    def __init__(self, time: datetime.datetime, amount: float) -> None: ...

class PositionActivity:
    """One position over a window: the signed size and mark at each end, and the
    fills, transfers, funding and other fees in between.

    `contract` is a `LinearPerpetual`, an `InversePerpetual`, a `QuantoPerpetual`, a `SpotPair` or a
    `ListedOption`. An inverse perpetual is valued at minus its notional, so its P&L is the fall in
    that notional. A spot holding takes no
    funding. It may be negative, and interest on an asset borrowed is then given
    in `fees`. A mark is needed where the size beside it is not zero.
    `opening_average_entry` is needed for realised and unrealised P&L unless
    the position opened flat. Cash from a venue settling a perpetual's
    unrealised P&L is not P&L and is left out.

    An option held to expiry needs its `settlement`: after it expires it has no
    mark. `opening_market` and `closing_market` explain why an option's opening
    size moved, given together; the closing one is read at the end, or when the
    position went flat or the option expired, whichever is first."""

    def __init__(
        self,
        label: str,
        contract: LinearPerpetual | InversePerpetual | QuantoPerpetual | SpotPair | ListedOption,
        *,
        opening_quantity: float = 0.0,
        closing_quantity: float = 0.0,
        opening_mark: MarkPrice | None = None,
        closing_mark: MarkPrice | None = None,
        opening_average_entry: float | None = None,
        fills: list[PositionFill] | None = None,
        transfers: list[PositionTransfer] | None = None,
        funding: list[FundingPayment] | None = None,
        fees: list[FeePayment] | None = None,
        settlement: OptionSettlement | None = None,
        opening_market: OptionMarket | None = None,
        closing_market: OptionMarket | None = None,
    ) -> None: ...

class IntradayPnl:
    """P&L between two UTC times: a row per position and a row per fill."""

    @property
    def settlement(self) -> str | None:
        """The asset every amount is in, or `None` without positions."""
    def records(self) -> Records:
        """One row per position. `opening_move`, `fills`, `transfers`, `funding`,
        `fees` and `residual` sum to `total`, and so do `realised`,
        `unrealised_change`, `unrealised_transferred`, `funding` and `fees`.
        Fees are negative when paid. `settlement_cash` is what an option paid at
        expiry, already in the lines. A figure whose input is unknown is `nan`."""
    def option_records(self) -> Records:
        """One row per option whose markets were given: why its `opening_move`
        happened.

        `model_move`, from a European Black-76 value, and `basis_move`, the
        change in mark less model, sum to `opening_move`. `theta` is time passing
        alone. `delta`, `gamma`, `vega` and `volga` are the moves in forward and
        volatility, `cross` their second-order effects together and with time,
        and `discounting` the discount factor's. With `higher_order`, what these
        leave, they sum to `model_move`. The two model prices are per unit of
        the underlying."""
    def fill_records(self) -> Records:
        """One row per fill, before its fee: `edge` against fair value and
        `market_move` since, which sum to `pnl`. `fee` is the amount paid, any
        `base_fee` included, and `time` is RFC 3339 text in UTC."""
    def total(self) -> float:
        """The positions' totals summed."""
    def residual(self) -> float:
        """The positions' residuals summed, which is round-off. What a model leaves
        of an option's move is `higher_order` in `option_records`."""

def zero_coupon_bond(
    currency: str,
    calc_method: int,
    settlement: datetime.date | str,
    maturity: datetime.date | str,
    *,
    face: float,
    discount_yield: float,
    day_count: DayCountFraction | str = "ACT/360",
    position: Position | str = "long",
) -> Instrument:
    """A zero-coupon bond: a short-dated zero-coupon government security quoted on a
    discount yield taken on the **face**.

    `calc_method` is the vendor calculation-type code the security books under —
    108 for French BTFs, 127 for Japanese JTDBs, 273 for Norwegian government zeros — and
    the quote convention is resolved from it. There is deliberately no argument
    for that convention: the security master owns it, and a caller who could
    supply one could contradict the master and still price.

    `day_count` *is* an argument, because every registered discount row declines to
    impose a coupon basis: the registry's own note says the basis is
    bond-specific for the zero-coupon families.
    """
class ZeroCouponQuotes:
    """The quotes a zero is traded on, and the price behind them. Every yield
    is a decimal."""

    @property
    def unit_price(self) -> float:
        """The price per unit of face."""
    @property
    def discount_yield(self) -> float:
        """The bank-discount yield the zero was booked at."""
    @property
    def money_market_yield(self) -> float:
        """The simple money-market yield on the zero's own day count."""
    @property
    def bond_equivalent_yield(self) -> float:
        """The semi-annually compounded bond-equivalent yield."""
    @property
    def quoted_yield(self) -> float:
        """The yield the zero's own market prints, under the convention its
        registered calculation method carries."""

def zero_coupon_quotes(instrument: Instrument) -> ZeroCouponQuotes:
    """The quotes a zero is traded on, and the price behind them, each read
    by its name.

    The price is per unit of face. `quoted_yield` is the number the zero's own
    market prints, under the convention its registered calculation method
    carries; `bond_equivalent_yield` is the semi-annually compounded ACT/365F
    yield that puts it beside a coupon note.
    """
def zero_coupon_inflation_swap(
    currency: str,
    index: str,
    base_date: datetime.date | str,
    maturity: datetime.date | str,
    *,
    notional: float,
    fixed_rate: float,
    lag_months: int = 3,
    day_count: DayCountFraction | str = "ACT/365.FIXED",
    accrual_compounding: AccrualCompounding | str = "compounded",
    base_index: float | None = None,
    receives: InflationReceives | str | None = None,
    index_interpolation: IndexInterpolation | str | None = None,
    payment_calendar: Calendar | None = None,
    payment_convention: BusinessDayConvention | str = "FOLLOWING",
) -> Instrument:
    """A zero-coupon inflation swap on `index`: one payment each side at
    `maturity`, the inflation side paying the index's growth from `base_date`
    and the fixed side the growth `fixed_rate` implies.

    Both dates are **observed** — each read `lag_months` earlier, a published
    fixing before the curve — on the same rule an inflation-linked bond's
    coupons are indexed by, unless `base_index` freezes an agreed base level onto the trade.
    `index_interpolation` (`"Month"` or `"Interpolated"`) states how each
    observation reads inside the month where the trade's convention is not the
    index's registered one.

    `accrual_compounding` names how the fixed rate accrues over the life, in the core's
    own vocabulary; a zero-coupon inflation swap is quoted compounded. A
    whole-year fixed side is `day_count="ACT/ACT.AFB"`, which counts a
    whole number of years as exactly that number, whatever leap days they cross.

    `payment_calendar` rolls the payment date under `payment_convention`: both
    sides pay and discount on the rolled maturity, and the index is still
    observed for the unadjusted one.

    ``base_index`` states an agreed base index level; the
    index ratio is the observed terminal level over it, in place of the level
    observed for ``base_date``.

    ``receives`` names the leg the holder receives: ``"inflation"`` (the
    default) or ``"fixed"``.
    """
def yoy_inflation_swap(
    currency: str,
    index: str,
    base_date: datetime.date | str,
    maturity: datetime.date | str,
    *,
    notional: float,
    fixed_rate: float,
    lag_months: int = 3,
    day_count: DayCountFraction | str = "ACT/365.FIXED",
    receives: InflationReceives | str | None = None,
    index_interpolation: IndexInterpolation | str | None = None,
    payment_calendar: Calendar | None = None,
    payment_convention: BusinessDayConvention | str = "FOLLOWING",
) -> Instrument:
    """A year-on-year inflation swap on `index`: a strip of annual index ratios
    against a strip of fixed coupons, each period settling on its own end date.

    The boundaries run annually from `base_date` up to and including `maturity`,
    unadjusted, and each observation reads them so: rolling a boundary would
    move what a daily-interpolated index reads. `payment_calendar` rolls only
    each period's payment date, under `payment_convention`. A whole-year fixed
    side is `day_count="ACT/ACT.AFB"`.

    ``receives`` names the leg the holder receives: ``"inflation"`` (the
    default) or ``"fixed"``. ``index_interpolation``
    reads every observation under ``"Month"`` or ``"Interpolated"`` in place
    of the index's registered rule.
    """
def yoy_inflation_cap_floor(
    currency: str,
    index: str,
    base_date: datetime.date | str,
    maturity: datetime.date | str,
    *,
    notional: float,
    strike: float,
    kind: CapFloorKind | str = "cap",
    lag_months: int = 3,
    day_count: DayCountFraction | str | None = None,
    payment_calendar: Calendar | None = None,
    payment_convention: BusinessDayConvention | str = "FOLLOWING",
) -> Instrument:
    """A year-on-year inflation cap or floor on `index`: a strip of options
    on the index's annual growth `I(end)/I(start) − 1`, struck at `strike`,
    over the year-on-year swap's periods on the same dates. Each optionlet
    reads the index's YoY vol surface.

    `payment_calendar` rolls each period's payment under
    `payment_convention`, as the swap's does; the observations stay
    unadjusted."""
def zero_coupon_inflation_cap_floor(
    currency: str,
    index: str,
    base_date: datetime.date | str,
    maturity: datetime.date | str,
    *,
    notional: float,
    strike: float,
    kind: CapFloorKind | str = "cap",
    lag_months: int = 3,
    day_count: DayCountFraction | str | None = None,
    payment_calendar: Calendar | None = None,
    payment_convention: BusinessDayConvention | str = "FOLLOWING",
) -> Instrument:
    """A zero-coupon inflation cap or floor on `index`: at `maturity` it pays
    `notional · max(ω(I(T)/I(T0) − (1+strike)^τ), 0)`, τ the `day_count`
    (ACT/365F when `None`) from `base_date` to `maturity`, so a cap less a
    floor is the zero-coupon inflation swap at `strike`. The option reads the
    index's CPI vol surface.

    `payment_calendar` rolls the payment date under `payment_convention`, as
    the swap's does: the option pays and discounts on the rolled maturity, and
    the index is still observed for the unadjusted one."""
def bond_future_option(
    contract: str,
    expiry: datetime.date | str,
    *,
    strike: float,
    currency: str,
    premium_style: PremiumStyle | str,
    kind: OptionKind | str = "call",
    exercise: ExerciseStyle | str = "american",
    contracts: float = 1.0,
    contract_size: float = 100_000.0,
    traded_premium: float = 0.0,
    position: Position | str = "long",
) -> Instrument:
    """An option on the listed bond future `contract`, priced off the market's
    quoted price for it and its option vol surface. A futures-style premium is
    margined and undiscounted, American exercise adding nothing; a paid premium
    is discounted to expiry, an American one priced by Barone-Adesi-Whaley.

    `contract_size` is the face one contract delivers, as `bond_future` takes
    it: 100,000 for most contracts, 200,000 for the CBOT 2-year. A price point
    is worth `contract_size / 100`."""
def bond_future_option_from_template(
    code: str,
    year: int,
    month: int,
    *,
    strike: float,
    kind: OptionKind | str = "call",
    contracts: float = 1.0,
    traded_premium: float = 0.0,
    position: Position | str = "long",
) -> Instrument:
    """The option of `year`-`month` under the futures option template `code`:
    its expiry by the exchange's rule, its underlying the quarterly future the
    month exercises into, and the venue's premium style, exercise style,
    currency and point value."""
def weekly_bond_future_option_from_template(
    code: str,
    expires_on: datetime.date | str,
    *,
    strike: float,
    kind: OptionKind | str = "call",
    contracts: float = 1.0,
    traded_premium: float = 0.0,
    position: Position | str = "long",
) -> Instrument:
    """The weekly option designated to expire on `expires_on` under the
    futures option template `code`: its last trading day and the quarterly
    future it exercises into by the exchange's weekly rule — a Friday weekly
    on a holiday trades last the business day before, and exercises into the
    first future whose quarterly option expires after it — the rest as
    `bond_future_option_from_template`. CBOT's and Eurex's weeklies are
    drafted; a day the exchange lists no weekly for is refused."""
def swap_conventions(
    effective: datetime.date | str,
    termination: datetime.date | str,
    *,
    template: str | Template | None = None,
    index: str | None = None,
) -> Records:
    """The conventions a swap booked between `effective` and `termination` on
    `template` (a registered overnight swap template code) or on `index` (a
    registered index code, whose family decides the swap) will carry, as a
    table of `field` and `value` — read before anything is booked, from the
    same builder `vanilla_swap` books through. Exactly one of the two is
    named."""
def vanilla_swap(
    currency: str,
    effective: datetime.date | str,
    termination: datetime.date | str,
    *,
    fixed_rate: float,
    index: str,
    notional: float,
    side: Side | str,
    accrual_compounding: AccrualCompounding | str | None = None,
) -> Instrument:
    """Builds a fixed-versus-floating interest-rate swap on `index`'s registered
    conventions.

    Calendar, frequency, roll, business-day convention, day counts, and payment
    lag are resolved from the template registry for the index — the same source
    the Rust surface uses, restated nowhere — so the nominally identical trade
    books identical cashflows from either surface. An overnight index builds an
    overnight swap; a term index a vanilla IBOR swap. An index the registry does
    not know raises, naming the registered indices.

    `accrual_compounding` says how an overnight leg turns its daily prints into a
    coupon rate: `"compounded"` for `(Π(1 + rᵢ·τᵢ) − 1)/Στ`, the SOFR and ESTR
    convention, or `"averaged"` for `Σ(rᵢ·τᵢ)/Στ`, the Fed Funds one. `None`
    takes the index's registered template at its word, which is what a caller
    booking a standard trade wants. Continuous accrual is refused: no market
    quotes an overnight leg that way. A term index has no strip to accumulate,
    so naming one here is refused rather than ignored.

    `side` is `"payer"`, which pays fixed, or `"receiver"`, which receives it
    — a `Side` or its spelling, as `ProductBuilder.with_side` takes one — and
    must be stated: leaving it out raises `ValueError` naming the two. The
    `notional` is taken as signed, so a negative notional flips every flow —
    the other side of the same trade — rather than being refused.
    """
class SigmaShape:
    """The shape a Hull-White volatility is calibrated in: ``Flat`` by least
    squares, or ``Piecewise``, one piece per strip expiry."""

    Flat: SigmaShape
    Piecewise: SigmaShape

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["SigmaShape"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "SigmaShape":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class BarrierKind:
    """Where a single barrier sits and what touching it does. Every
    ``barrier_kind`` takes the member or its string; a member is not its
    string."""

    DownIn: BarrierKind
    DownOut: BarrierKind
    UpIn: BarrierKind
    UpOut: BarrierKind

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["BarrierKind"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "BarrierKind":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class OptionKind:
    """An option's right: a ``Call`` or a ``Put``. Every option-pricing ``kind`` takes
    the member or its string; a member is not its string."""

    Call: OptionKind
    Put: OptionKind

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["OptionKind"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "OptionKind":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class CdsOptionStyle:
    """What a default before a CDS option's expiry does to it: ``SingleName``
    knocks out, ``FrontEndProtection`` settles it as the payer's protection,
    ``Index`` is an index option with its exercise price."""

    SingleName: CdsOptionStyle
    FrontEndProtection: CdsOptionStyle
    Index: CdsOptionStyle

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["CdsOptionStyle"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "CdsOptionStyle":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class CdsStrikeType:
    """How a CDS option's strike is quoted: ``Spread``, or ``Price`` per unit
    notional the holder enters the index at."""

    Spread: CdsStrikeType
    Price: CdsStrikeType

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["CdsStrikeType"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "CdsStrikeType":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class SwaptionSettlement:
    """How a swaption settles on exercise: into the swap (``Physical``) or for its
    value (``Cash``)."""

    Physical: SwaptionSettlement
    Cash: SwaptionSettlement

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["SwaptionSettlement"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "SwaptionSettlement":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class SwaptionEngine:
    """Which model prices a swaption: the market's vol ``Surface`` or ``HullWhite``.
    ``Instrument.engine()`` reads the code back."""

    Surface: SwaptionEngine
    HullWhite: SwaptionEngine

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["SwaptionEngine"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "SwaptionEngine":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class BondOptionEngine:
    """Which model prices a bond option: the bond's ``YieldVol`` or ``HullWhite``.
    ``Instrument.engine()`` reads the code back."""

    YieldVol: BondOptionEngine
    HullWhite: BondOptionEngine

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["BondOptionEngine"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "BondOptionEngine":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class PremiumStyle:
    """How an option on a future settles its premium: ``FuturesStyle``
    (margined daily, Eurex and ICE) or ``Paid`` up front (CBOT)."""

    FuturesStyle: PremiumStyle
    Paid: PremiumStyle

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["PremiumStyle"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "PremiumStyle":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class ExerciseStyle:
    """When an option on a future may be exercised: ``European`` or
    ``American``."""

    European: ExerciseStyle
    American: ExerciseStyle
    Bermudan: ExerciseStyle

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["ExerciseStyle"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "ExerciseStyle":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class CapFloorKind:
    """A ``Cap`` or a ``Floor``."""

    Cap: CapFloorKind
    Floor: CapFloorKind

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["CapFloorKind"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "CapFloorKind":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class AssetSwapKind:
    """How an asset swap is packaged: ``ParPar`` or ``Proceeds``."""

    ParPar: AssetSwapKind
    Proceeds: AssetSwapKind

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["AssetSwapKind"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "AssetSwapKind":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class CmeMaturityRounding:
    """How a CME contract group rounds a deliverable's maturity: to the ``Month``
    (the 2-, 3- and 5-year contracts) or the ``Quarter`` (the 10-year and bond
    contracts)."""

    Month: CmeMaturityRounding
    Quarter: CmeMaturityRounding

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["CmeMaturityRounding"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "CmeMaturityRounding":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class ProductBuilder:
    """A swap draft: a template's swap with every term defaulted, refined by
    verbs, struck by a stated rate or at par against a market.

    ``Template.swap(trade_date)`` opens one: effective at the template's spot
    from the trade date, ten years long, 10,000,000 notional, receiving fixed,
    and **no fixed rate**. Frozen: every ``with_*`` returns a new draft. A draft
    is not an instrument — it has no ``npv`` — and ``build()`` on one with no
    rate raises ``ValueError`` naming ``with_fixed_rate`` and ``at_par``.
    """

    def with_spread(self, spread: float) -> ProductBuilder:
        """Set the annual decimal spread on an overnight leg."""
    def with_spread_compounding(self, spread_compounding: OvernightSpreadCompounding | str) -> ProductBuilder:
        """Choose simple or daily spread compounding on an OIS."""
    def with_rounding_precision(self, rounding_precision: int | None) -> ProductBuilder:
        """Round the final decimal overnight rate to 0 through 16 places. None clears rounding."""
    def with_notional(self, notional: float) -> ProductBuilder:
        """This draft on ``notional``."""
    def with_fixed_rate(self, fixed_rate: float) -> ProductBuilder:
        """This draft at ``fixed_rate``."""
    def with_side(self, side: Side | str) -> ProductBuilder:
        """This draft on ``side``: ``"payer"`` pays fixed, ``"receiver"`` receives
        it. Anything else raises ``ValueError`` naming the two words."""
    def with_discount_key(self, key: str) -> ProductBuilder:
        """This draft discounting on the raw key ``key`` (``"USD-CSA-EUR"``, or
        a named curve such as ``"CSA-ACME-2026"``), overriding the family's
        default. The escape hatch: ``with_csa`` states a CSA, this a key. The
        last stated wins between this, ``with_csa`` and ``with_counterparty``."""
    def with_csa(self, csa: str) -> ProductBuilder:
        """This draft under the CSA ``csa``: a collateral currency (``"EUR"``)
        or the CSA's overnight index (``"EUR-ESTR"``), which names its
        currency. ``with_csa("EUR")`` on a USD draft discounts on
        ``USD-CSA-EUR``, ``with_csa("USD")`` on the USD curve. Anything else
        raises ``ValueError`` naming both forms. The last stated wins."""
    def with_counterparty(self, counterparty: Counterparty) -> ProductBuilder:
        """This draft facing ``counterparty``, collateralised under its CSA: a
        USD draft facing a EUR-CSA counterparty discounts on ``USD-CSA-EUR``.
        The collateral is the last stated between this and ``with_csa``."""
    def with_termination(self, termination: datetime.date | str) -> ProductBuilder:
        """This draft ending at ``termination``: a date, or a forward tenor such as
        ``"5Y"`` or ``"2Y2Y"`` read from the trade date and the template's spot,
        exactly as ``vanilla_swap`` reads one. ``with_maturity`` is the same
        verb under the desk's word."""
    def with_maturity(self, termination: datetime.date | str) -> ProductBuilder:
        """``with_termination`` under the desk's word: one verb, two spellings."""
    def build(self) -> Instrument:
        """The instrument at the rate stated. A draft with no rate raises
        ``ValueError`` naming ``with_fixed_rate`` and ``at_par``."""
    def at_par(self, market: MarketContext) -> Instrument:
        """The instrument struck at the par rate ``market`` implies on the
        draft's own dates — worth zero on ``market`` to the par solve's
        precision, carrying that rate as a number like any confirmed trade, and
        indistinguishable from ``vanilla_swap`` built with the same terms at it."""
    def __repr__(self) -> str: ...

class Template:
    """A resolved convention template, and the code it resolved from.

    Frozen: every ``with_*`` returns a new ``Template`` and leaves the
    receiver unchanged. A builder the family's conventions do not carry
    raises ``ValueError`` naming the code and the family, rather than
    returning an unchanged template.
    """

    def code(self) -> str:
        """The registry code this template resolved from."""
    def swap(self, trade_date: datetime.date | str) -> ProductBuilder:
        """A draft of this template's swap on ``trade_date``, every term
        defaulted: effective at spot, ten years long, 10,000,000, receiving
        fixed, and no fixed rate until ``with_fixed_rate`` or ``at_par(market)``.
        ``template("USD-SOFR-OIS").swap(VAL).at_par(market)`` is the commonest
        trade in one line. A template whose family builds no swap raises
        ``ValueError`` naming the family."""
    def family(self) -> TemplateFamily:
        """The template family's name — the same spelling a wrong-family refusal
        uses, so the two cannot drift.
        """
    def calendar(self) -> Calendar:
        """The calendar this template's schedules are built on — the resolved
        calendar itself, not a code that would have to be re-resolved.

        Handing back the engine's own handle is what makes a caller's date
        arithmetic the engine's: a code re-resolved on this side could differ
        from the one the template holds and nothing would say so. A family that
        carries no single schedule calendar is refused by name.
        """
    def spot_lag(self) -> str:
        """The spot lag this template's default effective date is taken at, as a
        tenor (`"2D"`). A family that carries none is refused by name.
        """
    def conventions(self) -> Records:
        """The conventions this template resolves for the products it drafts, one
        row per term the family carries: `leg` (`fixed`, `float`, `shared`, or a
        family's own leg names — a tenor basis swap's `spread` and `base`),
        `term` (`day_count`, `frequency`, `accrual_compounding`, `calendar`,
        `business_day_convention`, `roll_convention`, `date_generation`,
        `payment_lag`, `spot_lag`; for an FX vol template also `delta_convention`,
        `atm`, `butterfly`, `cut` and `max_tenor`) and `value`, the convention's
        canonical code.
        A term the family does not carry is absent, not blank; a family carrying
        no schedule conventions returns an empty table. What the override
        setters change, this reads back."""
    def spot_date(self, trade_date: datetime.date | str) -> datetime.date:
        """The default effective date this template takes for `trade_date` — the one
        seam every product builder and calibration helper resolves an effective
        date through.

        Exposed so that a caller can check their own date arithmetic against the
        engine's rather than assume it: `calendar()`, `spot_lag()` and the
        business-day primitives should compose to exactly this.
        """
    def with_spread(self, spread: float) -> Template:
        """Set the annual decimal spread on an overnight leg."""
    def with_spread_compounding(self, spread_compounding: OvernightSpreadCompounding | str) -> Template:
        """Choose simple or daily spread compounding on an OIS."""
    def with_rounding_precision(self, rounding_precision: int | None) -> Template:
        """Round the final decimal overnight rate to 0 through 16 places. None clears rounding."""
    def with_spot_lag(self, days: int) -> Template:
        """This template with the spot lag overridden, in business days.

        Accepted only where a constructor method on this class **reads** it:
        the zero-coupon swap, whose `zero_coupon_swap(valuation, tenor, ...)`
        derives its effective date from the lag.

        Every other family is refused, and the two refusals say different
        things. A family that carries no spot lag at all is told so. A family
        that carries one whose constructor here takes **explicit** dates is
        told *that* — because the field is real and a caller who set it would
        otherwise reasonably believe it had done something.
        """
    def with_meeting_node(self, node: MeetingNode | str) -> Template:
        """This meeting-OIS template with its calibration instruments noded at `node`:
        `"window_end"` (the default, where each decision's rate takes effect)
        or `"payment_date"` (the swap's payment date, for reconciling to a
        curve noded there; a turn is refused under it).
        Any other family raises `ValueError`."""
    def with_payment_lag(self, days: int) -> Template:
        """This template with the payment lag overridden, in business days.

        Accepted for the overnight and vanilla swap families, whose
        `vanilla_swap` here builds the legs the lag dates. A CDS carries one
        too, but this class has no CDS constructor for it to reach.
        """
    def with_business_day_convention(self, business_day_convention: BusinessDayConvention | str) -> Template:
        """This template generating its schedule under `business_day_convention`. Unadjusted,
        the accrual boundaries stay put, which is what makes
        `with_payment_convention` observable."""

    def with_payment_convention(self, business_day_convention: BusinessDayConvention | str) -> Template:
        """This template with its payment date rolled under `business_day_convention`,
        separate from the convention its schedule is generated with. The
        accrual does not move, and a payment lag already lands on a business
        day, so the convention bites where the lag is zero and the schedule is
        unadjusted."""

    def with_float_payment_convention(self, business_day_convention: BusinessDayConvention | str) -> Template:
        """This template with the **floating** leg's payment convention set,
        leaving the fixed leg on whatever `with_payment_convention` set. A
        swap's two sides need not follow the same market's agreement; naming
        only the shared convention still sets both."""

    def with_float_payment_lag(self, days: int) -> Template:
        """This template with the floating leg's own payment lag, leaving the
        fixed leg on the shared one."""

    def with_calendar(self, calendar: Calendar | str) -> Template:
        """This template generating on `calendar` — a `Calendar` or its lookup
        expression (`"USNY,GBLO"`) — rather than its registered business
        centres, FpML's `businessCenters` stated per trade. A payment lag with
        no payment calendar of its own rolls on it too. OIS, vanilla,
        zero-coupon and FRA templates take it; others refuse by name."""

    def with_date_generation(self, date_generation: DateGenerationRule | str) -> Template:
        """This template generating its swaps' schedules in `date_generation`'s
        direction: `"Backward"` from the termination, any stub at the front,
        as every registered G10 template declares, or `"Forward"` from the
        effective date, the stub at the back, as the onshore CNY templates do.
        An OIS or vanilla swap template takes it; another family raises
        `ValueError`."""

    def with_roll_convention(self, roll_convention: RollConvention | str) -> Template:
        """This template rolling its interior boundaries under `roll_convention`
        — a day of the month (`"20"`), `"EOM"`, `"IMM"` — rather than its
        registered roll. OIS and vanilla templates take it; a zero-coupon swap
        (one period) and the other families refuse by name."""

    def with_float_payment_calendar(self, calendar: Calendar | str) -> Template:
        """This template with the floating leg's own payment calendar, leaving
        the fixed leg on the shared one."""

    def vanilla_swap(
        self,
        trade_date: datetime.date | str | None = None,
        tenor: Period | str | None = None,
        *,
        effective: datetime.date | str | None = None,
        termination: datetime.date | str | None = None,
        fixed_rate: float,
        notional: float,
        side: Side | str,
        accrual_compounding: AccrualCompounding | str | None = None,
    ) -> Instrument:
        """A swap on this template's conventions, carrying any override applied:
        `tenor` from `trade_date`, or between **stated** dates `effective` and
        `termination`, as `contract_dates` reads them back.

        The product follows the template's index, not the verb's name: an
        overnight template builds an `OvernightIndexedSwap` and a term one a
        `VanillaSwap`, which is what `product()` reads back and `Lens.product`
        selects on.

        The quoted form takes the *valuation date* and a tenor such as `"5Y"`
        or `"2Y2Y"`: the swap starts at this template's spot date advanced by
        the forward start and runs the tenor from there, its termination spot
        plus tenor unadjusted for the schedule to roll. The stated form takes
        `effective`, the first accrual date, and `termination`, the last, by
        keyword. Each date has one name and one meaning; giving both forms, or
        half of one, raises `ValueError` naming what is missing.

        `side` is `"payer"`, which pays fixed, or `"receiver"`, which receives
        it — a `Side` or its spelling, as `ProductBuilder.with_side` takes one
        — and must be stated: leaving it out raises `ValueError` naming the
        two. The `notional` is taken as signed, so a negative notional flips every
        flow rather than being refused.
        """
    def forward_rate_agreement(
        self,
        trade_date: datetime.date | str | None = None,
        forward_start: Period | str | None = None,
        *,
        accrual_start: datetime.date | str | None = None,
        accrual_end: datetime.date | str | None = None,
        fixing_date: datetime.date | str | None = None,
        notional: float,
        struck_rate: float,
        side: Side | str,
    ) -> Instrument:
        """A forward-rate agreement on this template: from `trade_date` and
        `forward_start`, or over **stated** contract dates `accrual_start`,
        `accrual_end` and `fixing_date`, as `contract_dates` reads them back.
        Giving both forms, or only some of the stated dates, raises
        `ValueError`. `side` is `"payer"`, the buyer who pays the struck
        rate, or `"receiver"` — a `Side` or its spelling — and has no default:
        the Rust builder defaults to the payer and a swap to the receiver, so
        a Python caller states which rather than inherit either by accident."""
    def money_market(
        self,
        start: datetime.date | str,
        end: datetime.date | str,
        *,
        kind: MoneyMarketKind | str,
        direction: MoneyMarketDirection | str,
        rate: float,
        notional: float,
        interest_dates: list[datetime.date | str] | None = None,
    ) -> Instrument:
        """A money-market trade on this template, over explicit dates: a
        `kind` of `"deposit"` or `"loan"`, the desk `direction="lend"`ing the
        cash or `"borrow"`ing it, at the simple `rate`. `interest_dates` pays
        the interest on each of those dates as well, strictly inside the term
        (a hand-written schedule); without them it is paid once, at maturity.
        On an IRS template the trade fixes on the floating index and is valued
        on that index's curve: the calibration instrument that opens a projection ladder,
        pinning the index's forward over its term."""
    def tri_party_repo(
        self,
        start: datetime.date | str,
        end: datetime.date | str,
        *,
        side: RepoSide | str,
        cash: float,
        repo_key: str,
        allocation: list[tuple[FixedRateBond, float, float]],
        rate: float | None = None,
        spread: float | None = None,
        interest_dates: list[datetime.date | str] | None = None,
        valuation: RepoValuation | str | None = None,
    ) -> Instrument:
        """A tri-party repo drafted on this template: ``cash`` lent
        (``side="reverse"``) or borrowed (``"repo"``) at ``rate`` or ``spread``
        under the collateral ``repo_key``, its repo curve key (general
        collateral where the market holds none), against ``allocation``, each
        ``(bond, face, haircut)`` the agent has allocated. The cash leg is a
        repo's; the agent manages the basket's coupons, so the leg carries
        none. ``bonds.repo_margin`` reads the basket at its dirty value net of
        each haircut against the exposure. Optional interest dates split the
        funding periods. A valuation overrides the book mode."""
    def securities_loan(
        self,
        start: datetime.date | str,
        end: datetime.date | str,
        *,
        side: LoanSide | str,
        security: FixedRateBond,
        price: float,
        face: float,
        fee: float,
        rebate: float | None = None,
        margin_ratio: float | None = None,
        haircut: float | None = None,
        fee_valuation: FundingValuation | str = "mtm",
        fee_discounting: FundingDiscounting | str = "csa",
        repo_key: str | None = None,
        isin: str | None = None,
        repo_group: str | None = None,
        interest_dates: list[datetime.date | str] | None = None,
    ) -> Instrument:
        """A securities loan drafted on this template: `security` lent
        (`side="lend"`) or borrowed (`"borrow"`) on `face` face at `price`,
        for `fee` a year on its dirty value, accrued daily — each day's forward
        dirty value on the security's financing curve — and paid on each of
        `interest_dates` (monthly, say) and at the end. With `rebate`, against
        cash at that rate: the repo at the rebate, paid on the same dates, the
        lender of the security the borrower of the cash. Without, against
        other securities, which change hands and come back and value nothing
        on the loan. Haircut sizes cash collateral. Fee valuation accepts mtm
        or accrual, with csa or repo discounting for mtm."""
    def repo(
        self,
        start: datetime.date | str,
        end: datetime.date | str,
        *,
        side: RepoSide | str,
        collateral: FixedRateBond,
        price: float,
        rate: float | None = None,
        spread: float | None = None,
        face: float | None = None,
        cash: float | None = None,
        margin_ratio: float | None = None,
        haircut: float | None = None,
        coupons: CouponTreatment | str = "classic",
        repo_key: str | None = None,
        isin: str | None = None,
        repo_group: str | None = None,
        margin_basis: PriceBasis | str | None = None,
        interest_dates: list[datetime.date | str] | None = None,
        fx_rate: float | None = None,
        valuation: RepoValuation | str | None = None,
        include_security_leg: bool = False,
    ) -> Instrument:
        """A repo drafted on this template.

        Supply price per 100 on the margin basis (default dirty). Use either
        ``haircut`` in [0, 1) or ``margin_ratio``. Cash equals collateral value
        times (1 - haircut), or the full value if both quotes are omitted.

        Omitting valuation inherits the book's repo convention. Standalone trades
        and unconfigured books use discounted ``NetCash`` ("net_cash" or "mtm").
        ``NetCash`` includes the opening exchange through its date. ``OutstandingCash``
        discounts remaining interest and redemption only. ``Accrual`` reports principal
        plus unpaid interest earned since the last interest date, with no discounting.
        Accrual requires classic coupons. Before inception it reports principal.
        All modes return zero from maturity. The latter two modes accept
        ``include_security_leg=True`` to subtract dirty collateral from the lender's
        balance. The borrower has the opposite sign. Use net cash for par quotes.
        Package value always measures the complete exchanges.

        `interest_dates` pays the
        repo's interest at each date (a floating repo compounding each period),
        the far amount only the last period's. `end="open"` books an open repo:
        no far date, either side ending it on a business day's notice, so on
        any valuation day it is the repo ending on the template calendar's next
        business day, and is valued, risked and tabled as that repo.
        `fx_rate` (cash units per collateral unit) books a cross-currency repo
        on a bond in another currency, sized at that contract rate: classic,
        its coupons manufactured in the bond's currency, its margin the bond
        on its own currency's curve converted at spot, as its package value
        values the bond; a buy/sell-back is refused."""
    def rate_future(
        self,
        trade_date: datetime.date | str | None = None,
        *,
        accrual_start: datetime.date | str | None = None,
        accrual_end: datetime.date | str | None = None,
        contracts: float,
        traded_price: float,
        position: Position | str = "long",
        convexity_adjustment: float | None = None,
    ) -> Instrument:
        """A STIR futures position on this template: the front contract from
        `trade_date`, or over **stated** contract dates `accrual_start` and
        `accrual_end`, as `contract_dates` reads them back. Giving both forms,
        or only some of the stated dates, raises `ValueError`."""
    def reference_period(self, year: int, month: int) -> tuple[datetime.date, datetime.date]:
        """The reference period of this rate-future template's listed contract
        for a delivery month: the IMM quarter starting on the month's third
        Wednesday, or the calendar month itself."""
    def last_trading_day(self, year: int, month: int) -> datetime.date | None:
        """The day the listed contract for a delivery month stops trading under
        the exchange's rule — the template's calendar standing in for the
        exchange's — or `None` where the rule is not sourced."""
    def tick_size(self, year: int, month: int, *, as_of: datetime.date | str) -> float | None:
        """The listed contract's minimum price fluctuation on `as_of`, in index
        points, or `None` where the exchange's rule is not sourced."""
    def rate_future_contract(
        self,
        year: int,
        month: int,
        *,
        contracts: float,
        traded_price: float,
        position: Position | str = "long",
        convexity_adjustment: float | None = None,
    ) -> Instrument:
        """The listed futures contract of this template for a delivery month."""
    def zero_coupon_swap(
        self,
        trade_date: datetime.date | str | None = None,
        tenor: Period | str | None = None,
        *,
        effective: datetime.date | str | None = None,
        maturity: datetime.date | str | None = None,
        notional: float,
        fixed_rate: float,
        side: Side | str,
    ) -> Instrument:
        """A zero-coupon swap on this template: `tenor` from `trade_date`, or
        between **stated** dates `effective` and `maturity`, as
        `contract_dates` reads them back. Giving both forms, or only some of
        the stated dates, raises `ValueError`. `side` is `"payer"`, which pays
        fixed, or `"receiver"` — a `Side` or its spelling — and has no
        default, as `forward_rate_agreement`'s has none."""
    def nds(
        self,
        trade_date: datetime.date | str,
        tenor: Period | str,
        *,
        notional: float,
        fixed_rate: float,
        side: Side | str,
    ) -> Instrument:
        """A non-deliverable swap drafted from this NDS template.

        The local swap its market trades, `tenor` long from spot on
        `trade_date`, every payment of both legs settling in USD at the FX
        fixing two business days before it (BRL: Brazil and New York days).
        A tenor within the template's zero-coupon limit pays once at maturity.
        Any other family raises `ValueError`.
        `side` is `"payer"`, which pays fixed, or `"receiver"` — a `Side` or
        its spelling — and must be stated: leaving it out raises
        `ValueError` naming the two.
        """
    def vol_locator(self, locator: str) -> tuple[str, str]:
        """The tenor and the quote an FX vol template's `<tenor>:<quote>`
        locator addresses, each as the template spells it: `("3M", "25RR")`.
        A locator the template does not read — a tenor beyond its reach, a
        quote it does not take — raises `ValueError` naming the template and
        the locator.
        """
    def vol_quotes(self) -> list[str]:
        """The quotes an FX vol template takes per expiry, as the market spells
        them: `["ATM", "25RR", "25BF", "10RR", "10BF"]`."""
    def vol_dates(self, trade_date: datetime.date | str, tenor: Period | str) -> tuple[datetime.date, datetime.date]:
        """The `(expiry, delivery)` of an option quoted at `tenor` on an FX vol
        template, traded on `trade_date`: delivery first for months and years
        (spot plus the tenor, the expiry the spot lag before), expiry first for
        days and weeks. A tenor beyond the template's reach raises `ValueError`.
        """
    def ndf(
        self,
        trade_date: datetime.date | str,
        tenor: Period | str,
        *,
        notional: float,
        forward_rate: float,
        position: Position | str = "long",
    ) -> Instrument:
        """A non-deliverable forward drafted from this NDF template.

        `notional` of the settlement currency is bought (sold when `position` is `"short"`)
        against the reference currency at `forward_rate`. Spot, the value date
        and the fixing date come from the template's calendars and lags; the
        forward is cash-settled on the pair's FX key (`FX-USDKRW`) in the
        settlement currency. Any other family raises `ValueError`.
        """
    def cms_rate_bond(self, coupons: Leg, *, redemption: float = 1.0) -> Instrument:
        """Receive CMS coupons and redeem a fraction of face at maturity."""
    def amortising_cms_rate_bond(self, coupons: Leg) -> Instrument:
        """Return CMS principal reductions on the corresponding payment dates."""
    def generic_bond(
        self,
        coupons: Leg,
        *,
        face: float | None = None,
        issue: datetime.date | str | None = None,
        settlement_days: int = 0,
        ex_days: int = 0,
        maturity: datetime.date | str | None = None,
        compounds_per_year: int = 0,
        include_today: bool = False,
    ) -> Instrument:
        """Build a bond from received coupons or explicit payments including principal."""
    def float_float_swap(
        self,
        leg1: Leg,
        leg2: Leg,
        *,
        intermediate_exchange: bool = False,
        final_exchange: bool = False,
    ) -> Instrument:
        """Pair two floating legs with explicit per-period terms and optional principal exchanges."""
    def nonstandard_swap(self, fixed: Leg, floating: Leg, *, intermediate_exchange: bool = False, final_exchange: bool = False) -> Instrument:
        """Build a swap with explicit per-period terms and optional principal exchanges."""
    def nonstandard_swaption(self, swap: Instrument, exercise_dates: list[datetime.date | str], *, rebates: list[float] | None = None, rebate_lag: int = 0) -> Instrument:
        """Enter the remaining scheduled swap on exercise. Rebates are signed cash amounts."""
    def periodic_cpi_swap(self, indexed: Leg, funding: Leg, *, growth_only: bool = True) -> Instrument:
        """Exchange indexed real coupons and CPI principal against IBOR funding."""
    def multiple_reset_swap(self, fixed: Leg, floating: Leg) -> Instrument:
        """Exchange a fixed strip against multi-reset coupons with explicit compounding."""
    def float_float_swaption(
        self,
        expiry: datetime.date | str,
        effective: datetime.date | str,
        termination: datetime.date | str,
        *,
        notional: float,
        spread: float,
        normal_vol: float,
        direction: Direction | str = "receive",
    ) -> Instrument:
        """European basis option. Annual normal volatility is decimal. By default receive the spread leg."""

    def convertible_bond(
        self,
        issue: datetime.date | str,
        maturity: datetime.date | str,
        *,
        coupon: float,
        equity: str,
        conversion_ratio: float,
        face: float = 100.0,
    ) -> Instrument:
        """Maturity conversion into conversion_ratio shares per 100 face. Coupons are retained."""

    def catastrophe_bond(
        self,
        issue: datetime.date | str,
        maturity: datetime.date | str,
        *,
        coupon: float,
        intensity: float,
        loss_fraction: float,
        face: float = 100.0,
    ) -> Instrument:
        """First event reduces remaining payments by loss_fraction. Intensity is annual ACT/365F."""

    def tenor_basis_swap(
        self,
        effective: datetime.date | str,
        termination: datetime.date | str,
        *,
        notional: float,
        spread: float,
        spread_leg: str | None = None,
    ) -> Instrument:
        """A tenor basis swap on this template: the leg on `spread_leg` carries
        `spread` and is received, against the other index flat, paid.
        `spread_leg` defaults to the template's spread index — the first in its
        code, `EUR-EURIBOR-6M` for `EUR-EURIBOR-6M-3M-BASIS`; naming the other
        index moves the spread there, as a EUR 3s6s basis quoted on the 3M leg
        carries it."""
    def cross_currency_swap(
        self,
        effective: datetime.date | str,
        termination: datetime.date | str,
        *,
        notional: float,
        fx_rate: float,
        spread: float | None = None,
        fixed_rate: float | None = None,
        direction: Direction | str = "receive",
        own_curves: bool = False,
    ) -> Instrument:
        """A cross-currency swap on this template: ``spread=`` where the quoted
        leg floats, ``fixed_rate=`` where it is fixed; the other is refused by
        name.

        ``notional`` is in the quoted leg's currency, and ``fx_rate`` is units
        of the other leg's currency per one unit of the quoted leg's, whatever
        way the market quotes the pair: a CLP NDCCS quotes its CLP leg, so at a
        market of 950 CLP per USD it takes ``fx_rate=1/950``, not ``950``. A
        rate that is not positive and finite is refused when built; one that
        reads as the market's inverted (more than ten times off spot while its
        reciprocal is within ten times) is refused when valued. The swap values
        in the quoted leg's currency, or a non-deliverable one's settlement
        currency, whichever side ``direction`` puts the holder on: ``"pay"`` pays the
        quoted leg.
        ``own_curves=True`` books it with no CSA: each leg discounted on its
        own currency's curve (``discount(EUR)``, not ``discount(EUR-CSA-USD)``);
        a non-deliverable swap refuses it."""
    def with_leg_index(self, leg: SwapLeg | XccyLegSide | str, index: Index | str) -> Template:
        """This cross-currency template with ``leg`` (``"leg1"``, ``"leg2"`` or
        its currency) projecting on ``index``, an ``Index`` value or a registry
        code; its kind and currency follow the index. On an OIS template
        ``leg`` is ``"float"`` and ``index`` an overnight index in its
        currency — EONIA on the ESTR template."""
    def with_leg_conventions(
        self,
        leg: SwapLeg | XccyLegSide | str,
        *,
        frequency: Frequency | str | None = None,
        day_count: DayCountFraction | str | None = None,
        calendar: Calendar | str | None = None,
        business_day_convention: BusinessDayConvention | str | None = None,
        end_of_month: bool | None = None,
        date_generation: DateGenerationRule | str | None = None,
        payment_lag: int | None = None,
        projection: IborProjection | str | None = None,
        accrual_compounding: AccrualCompounding | str | None = None,
    ) -> Template:
        """This template with ``leg``'s conventions overridden; each argument
        left ``None`` keeps what the leg had.

        On a cross-currency template ``leg`` is ``"leg1"``, ``"leg2"`` or its
        currency. On an OIS, vanilla or zero-coupon swap template it is
        ``"fixed"`` or ``"float"``, and only the per-leg terms that family
        carries apply: OIS fixed ``frequency``/``day_count`` and float
        ``accrual_compounding``; vanilla fixed ``frequency``/``day_count``/
        ``business_day_convention`` (its schedule rolling apart from the
        float leg's) and float ``frequency``; ZCS fixed ``day_count``/``accrual_compounding`` and
        float ``frequency``/``day_count``. Any other term raises ``ValueError``
        naming it."""
    def with_quoted_leg(self, leg: SwapLeg | XccyLegSide | str) -> Template:
        """This cross-currency template quoting its spread on ``leg``."""
    def with_resetting_leg(self, leg: SwapLeg | XccyLegSide | str | None = None) -> Template:
        """This cross-currency template resetting ``leg``'s notional to the
        forward FX rate every period, or none for a constant notional."""
    def with_leg_fx(self, leg: SwapLeg | XccyLegSide | str, ndf: str | None = None) -> Template:
        """This non-deliverable cross-currency template with ``leg``
        (``"leg1"``, ``"leg2"`` or its currency) converting into the
        settlement currency at the fixing the registered NDF template ``ndf``
        dates, or, with ``None``, at none. A deliverable template, or a code
        that is not a registered NDF template, raises ``ValueError``."""
    def with_initial_exchange(self, initial: bool) -> Template:
        """This cross-currency template exchanging its notional at the start as
        well as the end, or, with ``False``, at the end alone. An opted-in
        initial exchange on a non-deliverable template converts at the deal
        rate (the swap's ``fx_rate``). A resetting template, or any other
        family, raises ``ValueError``."""
    def with_settlement_currency(self, currency: str) -> Template:
        """This NDS or non-deliverable cross-currency template settling in
        `currency`; a fixing sourced against USD crosses through USD into it. Any
        other family, or a deliverable cross-currency template, raises
        `ValueError` naming it."""
    def ndo(
        self,
        trade_date: datetime.date | str,
        tenor: Period | str,
        *,
        notional: float,
        strike: float,
        kind: OptionKind | str,
    ) -> Instrument:
        """A non-deliverable FX option drafted from this NDO template: a
        European `kind` on `notional` of the settlement currency at the
        absolute `strike`, expiring on its fixing date, settled in cash.
        Any other family raises `ValueError`."""
    def with_csa(self, csa: str) -> Template:
        """This cross-currency template under the CSA ``csa``: its overnight
        index (``"EUR-ESTR"``), or a collateral currency (``"EUR"``), read as
        the index that currency's shipped own curve calibrates on — a currency
        with none raises ``ValueError`` asking for the index code."""
    def cross_currency_legs(self) -> list[tuple[str, str, str]]:
        """Each leg's currency, index and role (quoted, resetting)."""

def template(code: str) -> Template:
    """The registered template under `code`, as a value."""
def templates() -> Records:
    """Every registered template: ``code`` (what ``template`` takes),
    ``family`` (as ``Template.family`` reads it), and the registry's ``group``
    and ``name``."""
def cme_conversion_factor(
    coupon: float,
    maturity: datetime.date | str,
    delivery: datetime.date | str,
    *,
    rounding: CmeMaturityRounding | str,
) -> float:
    """CME Treasury futures conversion factor at 6%, rounded to 4dp: ``"month"``
    rounding for the 2-, 3- and 5-year contracts, ``"quarter"`` for the 10-year
    and bond contracts. ``coupon`` is a decimal and ``delivery`` the first day
    of the delivery month.

    Every conversion factor takes the bond, then ``maturity`` where the bond is
    stated by its terms, then ``delivery``; what the exchange's formula needs
    beyond those is given by keyword."""
def eurex_conversion_factor(
    coupon: float,
    maturity: datetime.date | str,
    delivery: datetime.date | str,
    *,
    interest_start: datetime.date | str,
    first_coupon: datetime.date | str,
    notional_coupon: float = 0.06,
) -> float:
    """Eurex conversion factor for an annual-coupon EUR bond, rounded to 6dp.
    Rates are decimals."""
def eurex_btp_conversion_factor(
    coupon: float,
    maturity: datetime.date | str,
    delivery: datetime.date | str,
    *,
    interest_start: datetime.date | str,
    first_coupon: datetime.date | str,
    notional_coupon: float = 0.06,
) -> float:
    """Eurex conversion factor for a semi-annual BTP into the Euro-BTP future,
    rounded to 7dp: the EUR formula on half-year periods, each payment that
    rolls off a weekend or TARGET holiday discounted the further fraction of a
    period it rolls. Rates are decimals."""
def eurex_chf_conversion_factor(
    coupon: float,
    maturity: datetime.date | str,
    delivery: datetime.date | str,
    *,
    notional_coupon: float,
) -> float:
    """Eurex conversion factor for a CHF Swiss Confederation bond into the
    CONF future: whole years to maturity and full months to the next coupon,
    as Eurex's CHF document states it, unrounded. Rates are decimals."""
def ice_gilt_conversion_factor(
    bond: FixedRateBond,
    delivery: datetime.date | str,
    *,
    notional_coupon: float = 0.04,
) -> float:
    """ICE Long Gilt conversion factor: the clean price per unit nominal at
    the notional coupon on ``delivery``, the delivery month's first day, under
    gilt conventions, rounded to 7dp."""
def swap_from_legs(fixed: Leg, floating: Leg) -> Instrument:
    """A fixed-versus-floating swap from two legs, booked as one trade.

    The currency and index are read off the coupons and the collateral is the
    legs' shared discount key. Legs on two keys raise ``ValueError``; legs
    that are not a swap (a coupon on the wrong leg, two indices, two
    currencies, one side) raise ``PricingError`` naming why."""
def meeting_ois(
    template: str | Template,
    trade_date: datetime.date | str,
    locator: tuple[datetime.date | str, datetime.date | str] | int | datetime.date | str,
    *,
    fixed_rate: float,
    notional: float = 1.0,
    schedule: MeetingSchedule | None = None,
) -> Instrument:
    """A meeting-dated overnight swap on a meeting-OIS template
    (`"USD-SOFR-MeetingOIS"`): one fixed coupon at `fixed_rate` on the
    template's fixed day count against one compounded overnight coupon over
    the window `locator` names — a `(start, end)` pair, the n-th seeded
    meeting after `trade_date` closing at the next, or a meeting date closing at
    the next, the ordinal and the decision resolving to effective dates
    against `schedule` or the seeded one — both paid the template's payment
    lag after the window end (two business days for USD, as its OIS pays). An
    overnight indexed swap over
    one period: it prices, quotes a `par_rate` and risks as one. An unseeded
    bank or an exhausted schedule raises `ValueError` naming it.
    """
def swap_template(
    name: str,
    index: Index | str,
    *,
    frequency: Frequency | str,
    fixed_day_count: DayCountFraction | str,
    calendar: Calendar,
    business_day_convention: BusinessDayConvention | str = "MODFOLLOWING",
    spot_lag: int = 2,
) -> Template:
    """A vanilla swap template of the caller's own: fixed at `frequency`
    on `fixed_day_count` against the term `index`, an `Index` value (built from
    conventions, say) or a registry code, paying on the index's tenor and
    accruing on its day count, scheduled on `calendar` under
    `business_day_convention` from `spot_lag` business days after valuation.
    Refine it with the template's `with_*` methods —
    `with_leg_conventions("float", frequency=)` where the floating leg pays
    otherwise — and draft on it with `vanilla_swap`, as on a registered
    template. It never enters the registry; it carries `name`."""
def cross_currency_template(
    name: str,
    leg1: Index | str,
    leg2: Index | str,
    *,
    collateral: str,
    quoted_leg: XccyLegSide | str = "leg1",
    resetting_leg: XccyLegSide | str | None = None,
    spot_lag: int = 2,
    settlement: str | None = None,
) -> Template:
    """A cross-currency template of the caller's own: a leg on the index
    `leg1` against one on `leg2` — each an `Index` value, keyed under its
    code, or a registry code, or a currency code such as `"USD"` for a fixed
    leg in that currency — collateralised under the overnight index
    `collateral`. A fixed leg pays annually on ACT/365.FIXED, rolling
    Modified Following with end-of-month on the currency's settlement
    centre, generated backward and paying on the period end; refine it with
    `with_leg_conventions`, and quote it with `cross_currency_swap(fixed_rate=)`
    when it is the quoted leg. A code that is neither an index nor a
    currency is refused by name. With `settlement`, it is non-deliverable: a leg not
    in `settlement` converts into it at the fixing of the NDF template
    `Template.with_leg_fx` names for it.

    Each leg takes its index's conventions: an overnight index a compounded
    leg, quarterly and paying two days late; an IBOR index a term leg at its
    own tenor, day count, calendar and fixing lag. `quoted_leg` carries the
    spread; `resetting_leg`, if given, has its notional reset to the forward
    FX rate every period, and none resets otherwise. Refine any convention
    with `with_leg_conventions`. The template never enters the registry; it
    carries `name`.
    """
def cross_currency_calibration_instruments(
    template: str | Template,
    valuation: datetime.date | str,
    tenors: list[Period | str],
    quotes: list[float],
    notional: float,
    fx_rate: float,
) -> list[tuple[datetime.date, Instrument, float]]:
    """The `(pillar, instrument, basis)` calibration instruments for a collateral curve, built from
    the basis-swap `template` at `tenors` (periods such as `"1Y"`) and their
    quoted bases, dated by the template's own conventions; what
    `calibrate_cross_currency` takes. `template` is a registered code or a
    `Template`, registered or customised.
    """
def par_calibration_instruments(
    template: str | Template,
    valuation: datetime.date | str,
    quotes: Mapping[str, float] | list[tuple[str, float]],
    notional: float = 1.0,
) -> list[CalibrationInstrument]:
    """The par swap calibration instruments, each carrying the tenor it was quoted at: the swap
    ``template``'s swap from its spot date to each tenor at the quoted fixed
    rate, noded at its final payment date, in pillar order — what
    ``calibration.curve`` takes. ``quotes`` is a mapping of tenor to rate or a
    list of ``(tenor, rate)`` pairs; ``template`` a registered code or a
    ``Template``."""

def credit_default_swap(
    trade_date: datetime.date | str,
    reference: str,
    currency: str,
    tenor: Period | str | None = None,
    *,
    maturity: datetime.date | str | None = None,
    notional: float,
    coupon: float,
    side: ProtectionSide | str = "buyer",
    upfront: float | None = None,
    fixed_recovery: float | None = None,
    accrual_on_default: AccrualOnDefault | str = "proportional",
    protection_start: datetime.date | str | None = None,
) -> Instrument:
    """A single-name CDS on the standard (CDS2015) template. `reference` is
    what the contract references: a bare entity (`"ACME"`) on the template's
    standard tier and clause — senior unsecured under XR14 — or the full
    `ENTITY/SENIORITY/DOCCLAUSE` spelling (`"ACME/SubTier2/MM14"`) for another
    tier or clause. The curve the contract is valued on is that reference in
    `currency`, the identity `MarketContext.with_credit_curve` keys by.
    `protection_start` is a forward start: protection
    from that date, the premium leg keeping the coupons whose accrual ends
    after it, settlement the trade's. The maturity is rolled off the trade
    date and a whole-year `tenor` (`"5Y"`), or is the **stated** `maturity` a
    confirm carries (an 18-month or off-cycle contract); giving both, or
    neither, raises `ValueError`."""
def index_credit_default_swap(
    family: CreditIndexFamily | str,
    trade_date: datetime.date | str,
    series: int,
    tenor: Period | str | None = None,
    *,
    maturity: datetime.date | str | None = None,
    notional: float,
    side: ProtectionSide | str = "buyer",
    version: int = 1,
    index_factor: float | None = None,
    upfront: float | None = None,
    fixed_recovery: float | None = None,
    protection_start: datetime.date | str | None = None,
) -> Instrument:
    """An index CDS on `family` (`"CDX.NA.IG"`, `"CDX.NA.HY"`, `"ITRAXX.EUROPE"`
    or `"ITRAXX.XOVER"`), `series`,
    at the family's standard coupon, maturing where the series does at a
    whole-year `tenor` (`"5Y"`) or on the stated `maturity`, exactly one. The
    contract is valued on the index
    identity `FAMILY.SERIESvVERSION` (`"CDX.NA.IG.46v1"`), the key the market
    pins its curve under; `version` is 1 at launch and each credit event moves
    the contract to the next. `protection_start` is a forward start, as on
    `credit_default_swap`: an option's underlying protecting from the day
    after the expiry.
    """
def credit_default_swap_option(
    underlying: Instrument,
    expiry: datetime.date | str,
    *,
    strike: float,
    side: Side | str,
    position: Position | str = "long",
    style: CdsOptionStyle | str = "single_name",
    strike_type: CdsStrikeType | str = "spread",
) -> Instrument:
    """A European option on the CDS `underlying`, booked like any product and
    priced off the market's credit vol surface for the underlying's name.

    `side` is a `Side`: a payer holds the right to buy protection at
    the `strike` spread, a receiver the right to sell it; `position="short"` is the
    seller. `style` is a `CdsOptionStyle`: `SingleName` knocks out on a default
    before `expiry`, `FrontEndProtection` adds a payer's front-end protection
    instead, and `Index` prices an index option with its exercise price. An
    index CDS underlying is taken at its index factor. `strike_type` is a
    `CdsStrikeType`: `Spread`, or `Price` per unit notional under the index
    style, the exercise upfront then `1 − price`."""
def credit_linked_note(
    trade_date: datetime.date | str,
    reference: str,
    currency: str,
    tenor: Period | str | None = None,
    *,
    maturity: datetime.date | str | None = None,
    notional: float,
    coupon: float,
    position: Position | str = "long",
    fixed_recovery: float | None = None,
) -> Instrument:
    """A funded credit-linked note on `reference` — a bare entity on the
    standard template's tier and clause, or a full `ENTITY/SENIORITY/DOCCLAUSE`
    spelling, as `credit_default_swap` takes it — held by the investor unless
    `position` is `"short"`, the issuer's side. It matures on the standard roll of a whole-year `tenor` (`"5Y"`)
    or on the stated `maturity`, exactly one.
    """
def credit_linked_swap(
    reference: str,
    currency: str,
    legs: list[tuple[Leg, LegRole | str]],
    *,
    accrual_on_default: AccrualOnDefault | str | None = None,
    fixed_recovery: float | None = None,
    default_payment_time: DefaultPaymentTime | str = "at_default",
) -> Instrument:
    """A credit-linked swap on `reference` in `currency`, paying `legs`, each a
    `(leg, role)` pair — the leg as built, in its own currency and on its own
    discount key; the role `independent`, `contingent`, `default` or
    `recovery` (or the `LegRole` member). A leg in another currency prices on
    the entity's curve in that currency and converts at spot.
    `accrual_on_default` names how a contingent coupon's accrual to the
    default settles: `halfway` (the default), `none` or `proportional`.
    `fixed_recovery` fixes the contract's
    recovery, else the trade currency's curve supplies the market's.
    `default_payment_time` is `at_default`, `at_period_end` or `at_maturity`.
    """
def cdo_tranche(
    family: CreditIndexFamily | str,
    trade_date: datetime.date | str,
    series: int,
    tenor: Period | str | None = None,
    *,
    maturity: datetime.date | str | None = None,
    pool_notional: float,
    attach: float,
    detach: float,
    coupon: float,
    side: ProtectionSide | str = "buyer",
    version: int = 1,
    index_factor: float | None = None,
    upfront: float | None = None,
    fixed_recovery: float | None = None,
    recovery_floor: float | str | None = None,
    factor_dof: float | str | None = None,
    idiosyncratic_dof: float | str | None = None,
    names: int | None = None,
) -> Instrument:
    """A synthetic CDO tranche `[attach, detach)` of an index pool, paying
    `coupon` (a decimal) and maturing where the series does at a whole-year
    `tenor` (`"5Y"`) or on the stated `maturity`, exactly one. With
    `index_factor`, the tranche on a pool that has lost names: the points are
    on the surviving pool, the legs on `pool_notional * index_factor`. With
    `recovery_floor`, Amraoui-Hitier stochastic recovery: recovery falls with
    the common factor towards the floor, each name's expected loss staying
    its CDS's, so loss moves from the junior tranches to the seniors. A floor
    outside [0, 1) raises ValueError; one above the mean recovery is refused
    at pricing. With `factor_dof` and `idiosyncratic_dof`, both or neither,
    the Hull-White double-t copula (Rust `with_student_t`): the factor and
    each name Student-t scaled to unit variance, so loss moves to the senior
    tranches; a dof not above 2, or one without the other, raises
    ValueError. `"Market"` in place of a number reads the market's mark for
    the tranche's index (`MarketContext.with_recovery_floor` /
    `with_copula_dof`) with a risk row — the recovery floor on the recovery
    axis, the degrees of freedom on the correlation axis; both degrees of
    freedom come from the same source. With `names`, the tranche is valued
    on a finite homogeneous pool of that many identical names, the conditional number of defaults binomial,
    rather than in the large-pool limit; Gaussian copula and a constant
    recovery only, and zero names raises ValueError."""
def nth_to_default_swap(
    trade_date: datetime.date | str,
    references: list[str],
    n: int,
    currency: str,
    tenor: Period | str | None = None,
    *,
    maturity: datetime.date | str | None = None,
    notional: float,
    coupon: float,
    correlation: float | None = None,
    correlation_key: str | None = None,
    side: ProtectionSide | str = "buyer",
    fixed_recovery: float | None = None,
    factor_dof: float | None = None,
    idiosyncratic_dof: float | None = None,
    copula_dof_key: str | None = None,
) -> Instrument:
    """An nth-to-default basket on `references`, paying `coupon` (a decimal) to
    the standard roll of a whole-year `tenor` (`"5Y"`) or the stated
    `maturity`, exactly one, under one pairwise correlation:
    `correlation`, a contract term with no risk row, or `correlation_key`, the
    market's basket correlation under that key — exactly one. Each entity is
    the market key its curve is under: a full identity
    (`"ACME/SubTier2/XR14/USD"`, `"CDX.NA.IG.46v1"`) as given, or a bare
    entity on the standard template's tier and clause in `currency`. With
    `factor_dof` and `idiosyncratic_dof`, both or neither, the double-t
    copula (Rust `with_student_t`); or with `copula_dof_key`, a credit index
    id, the double-t on the degrees of freedom the market marks for it with
    `MarketContext.with_copula_dof`, each with a risk row (Rust
    `on_market_copula_dof`)."""
def european_swaption(
    underlying: Instrument,
    expiry: datetime.date | str,
    *,
    strike: float,
    side: Side | str,
    engine: SwaptionEngine | str = "surface",
    settlement: SwaptionSettlement | str = "physical",
) -> Instrument:
    """A European option to enter `underlying` at `expiry`, struck at `strike`,
    `payer` or `receiver`. `settlement` is `physical` — the payoff on the swap's
    own annuity — or `cash`, the par-yield annuity the EUR market settles on:
    the fixed leg discounted at the forward swap rate from the swap's start."""
def bermudan_swaption(
    underlying: Instrument,
    exercise_dates: list[datetime.date | str],
    *,
    strike: float,
    side: Side | str,
) -> Instrument:
    """A Bermudan swaption on `underlying`, exercisable on each of
    `exercise_dates` — priced on the Hull–White lattice, so its market needs
    the model pinned.
    """
def callable_swap(
    swap: Instrument,
    exercise_dates: list[datetime.date | str],
    *,
    callable_by: CallableBy | str = "holder",
) -> Instrument:
    """`swap` — a vanilla or overnight swap — cancellable on `exercise_dates` by
    `callable_by`: `"holder"` (a right bought) or `"counterparty"` (a right
    sold). Valued as the swap plus a Bermudan struck at its fixed rate on the
    Hull-White lattice, so its market needs the
    model pinned."""
def bond_calibration_instrument(
    bond: FixedRateBond,
    quote: float,
    measure: BondMeasure | str,
    reference: datetime.date | str,
    yield_convention: YieldConvention | str = "Default",
    day_count: DayCountFraction | str | None = None,
) -> CalibrationInstrument:
    """A priced calibration instrument from a `clean`, `dirty` or `yield` quote, the measure
    read as a bond quote's is (`clean_price` and `dirty_price` are accepted
    too). A price is per 100 of the face alive at `reference` — the market's basis, and the
    reported one for a bullet.

    `reference` is the date the quote settles on. It may follow the curve's
    own reference — a bond quoted T+1 — and the solver then compares the quote
    with the bond's value on that date, forwarded on the curve under solve."""
def bond_option(
    bond: FixedRateBond | Instrument,
    expiry: datetime.date | str,
    *,
    strike: float,
    strike_kind: BondStrikeKind | str = "clean",
    kind: OptionKind | str = "call",
    settlement: datetime.date | str | None = None,
    engine: BondOptionEngine | str = "yield_vol",
    repo_key: str | None = None,
    yield_vol: str | None = None,
) -> Instrument:
    """An option on a fixed-rate bond, struck on its `"clean"` or `"dirty"` price or
    its `"yield"`, priced under the `"yield_vol"` or `"hull_white"` engine. A
    price strike is per 100 of the face alive at exercise settlement, so an
    amortising bond is struck on its outstanding face. `yield_vol` names the
    bond yield vol surface the option reads, as pinned by
    `MarketContext.with_bond_yield_vols`; omitted, the bond's currency's.
    """
def bond_future(
    delivery: datetime.date | str,
    basket: list[Mapping[str, Any]],
    *,
    repo_day_count: DayCountFraction | str | None = None,
) -> BondFuture:
    """A bond future delivering `basket` on `delivery`, each row
    `{"bond", "conversion_factor"}` with an optional `"key"`.

    A row's `key` names its row and is the security-tier key of the carry
    cascade — a repo curve stored under it carries that deliverable's forward.
    An entry with no key names itself by its position and starts its cascade
    at the currency tier. The group tier is not nameable here: pass the
    group's key as `key` to carry on a group curve.

    `repo_day_count` is the basis every row's implied repo is quoted on; by
    default each deliverable currency's money-market basis — ACT/360 for USD,
    EUR, CHF, SEK, NOK and DKK, ACT/365F otherwise.
    """
def bond_future_position(
    future: BondFuture,
    *,
    contracts: float,
    contract_size: float,
    traded_price: float,
    position: Position | str = "long",
) -> Instrument:
    """A position in `future`: `contracts` contracts, each delivering
    `contract_size` of face, struck at `traded_price` per 100.

    Unlike `bond_future`, this **is** an `Instrument` and joins a book. Its
    value is `side · contracts · (contract_size / 100) · (model − traded)`,
    undiscounted — a daily-margined future settles variation margin — where
    the model price comes off the cheapest-to-deliver's forward.

    The basket is the future's, already resolved: no security master is
    consulted at pricing time, and each row carries on its own repo cascade —
    its key, its repo group, its currency, then the discount curve.
    """
def payment_in_kind_bond(
    currency: str,
    issue: datetime.date | str,
    maturity: datetime.date | str,
    *,
    rate: float,
    frequency: Frequency | str,
    day_count: DayCountFraction | str,
    face: float,
    security_spread: str | None = None,
    accrual_calendar: Calendar | None = None,
    business_day_convention: BusinessDayConvention | str = "FOLLOWING",
    settlement_days: int | None = None,
    settlement_calendar: Calendar | None = None,
) -> Instrument:
    """A bond that pays its coupon in more of itself: the face accretes at `rate`
    instead of paying cash.

    `accrual_calendar` rolls every capitalisation boundary under
    `business_day_convention`, as `FixedRateBond.with_accrual_adjustment`
    does; the default accrues unadjusted. `settlement_days` business days on
    `settlement_calendar`, given together, are the lag `bonds.settlement_date`
    walks.
    """
class RepackRole:
    """Who holds a booked repack note: the bank's swap facing the SPV
    (``SwapCounterparty``) or the notes per unit notional (``Noteholder``)."""

    SwapCounterparty: RepackRole
    Noteholder: RepackRole

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["RepackRole"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "RepackRole":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class RepackEngine:
    """How a repack note's gap is priced: ``Independent`` of rates, or
    ``Correlated`` through the issuer's Gaussian intensity."""

    Independent: RepackEngine
    Correlated: RepackEngine

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["RepackEngine"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "RepackEngine":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class ValuationTrigger:
    """A repack note's valuation trigger: terminate when the collateral's market
    value falls below `level` of notional on a monitoring date, selling it
    `liquidation_lag_days` later."""

    def __init__(
        self, level: float, monitoring: list[datetime.date | str], liquidation_lag_days: int
    ) -> None: ...
    @property
    def level(self) -> float:
        """The trigger level as a fraction of notional."""
    @property
    def monitoring(self) -> list[datetime.date]:
        """The monitoring dates."""
    @property
    def liquidation_lag_days(self) -> int:
        """Calendar days from a breach to the sale."""

def repack_note(
    asset_swap: Instrument,
    issuer: str,
    *,
    notional: float,
    repack_role: RepackRole | str = "swap_counterparty",
    engine: RepackEngine | str = "independent",
    trigger: ValuationTrigger | None = None,
) -> Instrument:
    """A single-asset repack note on `asset_swap` — the SPV's, as its buyer —
    whose collateral is issued by `issuer`, booked from `repack_role`, its gap priced
    under `engine`. Raises `ValueError` for a notional unlike the swap's, a sold
    swap or a malformed trigger."""

class GapCharge:
    """A repack note's gap charge and its rows."""

    def charge(self) -> float:
        """The charge: the sum of the rows' contributions, in currency."""
    def records(self) -> Records:
        """`date`, `default_probability`, `expected_gap` (given default there,
        undiscounted, at the date) and `contribution` (this date's part of the
        charge, discounted to today) per default date."""

def repack_gap(note: Instrument, market: MarketContext) -> GapCharge:
    """The repack gap charge of `note` against `market`, under the note's engine."""

class SimulatedGap:
    """A repack note's simulated gap: the charge, its standard error, its legs
    and its profile."""

    def charge(self) -> float:
        """The charge: the mean of the paths' discounted gaps, in currency."""
    def standard_error(self) -> float:
        """The charge's standard error, over antithetic pair means when paired."""
    def legs(self) -> Records:
        """`leg` (`diffusive_default`, `crisis_default`, `trigger_gapped`,
        `trigger_slow`) and `charge`: the charge split by what ended the note."""
    def profile(self) -> Records:
        """`date`, `default_weight`, `expected_gap`, `pfe` per default date."""

def simulate_repack_gap(
    note: Instrument,
    market: MarketContext,
    *,
    paths: int = 20000,
    seed: int = 0x5EED,
    antithetic: bool = True,
    pfe_quantile: float = 0.95,
    repeat_crises: bool = False,
    recovery_volatility: float = 0.0,
) -> SimulatedGap:
    """The repack gap of `note` against `market` by Monte Carlo: crises, the
    valuation trigger and its liquidation lag included. With
    `recovery_volatility`, the recovery a default pays is beta-distributed
    about the issuer's market recovery with that standard deviation and
    integrated at each default; zero keeps it fixed. A model setting, with no
    risk row. Raises `ValueError` for fewer than two paths, an odd path count
    under antithetics, a quantile outside (0, 1), or a negative recovery
    volatility; one too wide for a beta raises when the run starts."""

def simulate_repack_gap_risk(
    note: Instrument,
    market: MarketContext,
    *,
    paths: int = 20000,
    seed: int = 0x5EED,
    antithetic: bool = True,
    pfe_quantile: float = 0.95,
    repeat_crises: bool = False,
    recovery_volatility: float = 0.0,
) -> Records:
    """`input` and `value`: the simulated gap's sensitivity to every lifted
    input of `market`, by a central difference on common random numbers."""

def asset_swap(
    bond: Instrument,
    start: datetime.date | str,
    index: str,
    float_frequency: Frequency | Period | str,
    *,
    notional: float,
    dirty_price: float,
    spread: float,
    kind: AssetSwapKind | str = "par_par",
    position: Position | str = "long",
    fx_rate: float | None = None,
) -> Instrument:
    """A bond bought at `dirty_price` and settling on `start`, packaged with a
    floating leg on `index` that starts there and resets every
    `float_frequency` to the bond's maturity. Valued against the index's
    projection curve, so a basis to the discount curve lands in the spread.
    With `fx_rate` (index currency per bond currency), a bond in another
    currency than the index: the cross-currency package, its floating leg on
    the convention's notional converted at that rate (par, or the proceeds),
    the bond's flows valued on its own curve under the index currency's CSA and
    converted at spot."""
def curve_pin(
    currency: str, date: datetime.date | str, reading: CurveReading | str = "discount_factor"
) -> Instrument:
    """A curve's own reading at a date as an instrument — `discount_factor` or
    `zero_rate` of the currency's discount curve — so a curve node can be pinned
    directly: `CalibrationInstrument.priced(date, curve_pin(...), value, 1.0)`."""

def fx_forward(
    base: str,
    quote: str,
    *,
    base_amount: float,
    contract_rate: float | None = None,
    value_date: datetime.date | str,
    settlement_index: str | Index | tuple[str, str] | None = None,
    fixing_date: datetime.date | str | None = None,
    settlement_currency: str | None = None,
    quote_amount: float | None = None,
) -> Instrument:
    """An FX forward, or a non-deliverable one when `settlement_index` (an FX
    key, an `Index.fx`, or a `(reference_key, settlement_key)` tuple crossing
    two keys through USD), `fixing_date` and `settlement_currency` are given.
    A tuple whose keys share no USD leg raises `ValueError` naming them.

    The rate is `contract_rate`, or `quote_amount` exchanged for `base_amount`
    — `|quote_amount| / |base_amount|`. Exactly one is
    given."""
def fx_swap(near: Instrument, far: Instrument) -> Instrument:
    """An FX swap: a near forward and an opposite far forward on one pair."""
def fx_digital(
    base: str,
    quote: str,
    *,
    base_amount: float,
    kind: OptionKind | str,
    expiry: datetime.date | str,
    strike: float,
) -> Instrument:
    """Cash digital paying one quote unit per unit of notional strictly in the money at expiry."""

def fx_geometric_asian(
    base: str,
    quote: str,
    *,
    base_amount: float,
    kind: OptionKind | str,
    expiry: datetime.date | str,
    strike: float,
) -> Instrument:
    """European option on continuously sampled geometric mean FX from valuation to expiry at flat equivalent carry and volatility."""

def fx_quanto(
    base: str,
    quote: str,
    *,
    base_amount: float,
    kind: OptionKind | str,
    expiry: datetime.date | str,
    strike: float,
    settlement: str,
    conversion: float,
    cross_vol: float,
    correlation: float,
) -> Instrument:
    """European FX option paid in a third currency at fixed conversion units per quote. Supply annual cross volatility and correlation with settlement per quote."""

def fx_option(
    base: str,
    quote: str,
    *,
    base_amount: float,
    kind: OptionKind | str,
    expiry: datetime.date | str,
    value_date: datetime.date | str,
    strike: float | None = None,
    delta: float | None = None,
    settlement_index: str | Index | tuple[str, str] | None = None,
    fixing_date: datetime.date | str | None = None,
    settlement_currency: str | None = None,
    quote_amount: float | None = None,
    exercise: ExerciseStyle | str = "european",
    collateral: str | None = None,
) -> Instrument:
    """A vanilla FX option on `base_amount` of `base`, struck at an absolute
    `strike`, at the option's own unsigned `delta` under the surface's
    convention, resolved against the smile, or as the `quote_amount` exchanged
    for `base_amount` — exactly one of the three;
    a non-deliverable option, its payoff paid in cash at the fixing, when
    `settlement_index`, `fixing_date` and `settlement_currency` are all given.
    `exercise="american"` values it exercisable on any day to expiry, by
    Barone-Adesi–Whaley on today's spot and the forward. `collateral` books it
    under one collateral currency: a leg in that currency on its own curve, the
    other on its currency's curve under that collateral — a EUR/USD option
    under `"USD"` reads `EUR-CSA-USD`, whose forward is the market's outright.
    Omitted, each leg reads its own currency's curve.
    """
def callable_bond(
    bond: FixedRateBond,
    schedule: list[Mapping[str, Any]],
    issuer: str | None = None,
    security_spread: str | None = None,
    *,
    make_whole: list[tuple[datetime.date | str, float]] = ...,
    exercise: ExerciseStyle | str = "bermudan",
) -> Instrument:
    """A bond with a call/put `schedule` of rows `{"date", "price", "kind"}`,
    `kind` a `"call"` or a `"put"` and the price clean, each with an optional
    `"basis"` of `"clean"` or `"dirty"`; an empty schedule
    is the bullet under the same lattice. `make_whole` books issuer make-whole
    calls as `(date, spread_bp)` — data only, never exercised on the lattice.
    `issuer` tags the bond's credit; `security_spread` its own spread key. A
    price is per 100 of the face alive on its date, so an amortising
    (sinking-fund) bond is called on its outstanding face.

    `exercise` is `"bermudan"` (the default: each right on its date alone) or
    `"american"`: each right runs from its date up to the slice before the
    next entry's, exercisable on every lattice slice at its price plus that
    day's accrued when the price is clean, and the last entry on its date:
    American exercise, with the schedule dates bounding the window.
    """
def calibrate_sabr(
    grid: RateVolSurface, forwards: list[list[float]], spec: SabrSpec
) -> SabrFit:
    """Fits SABR to every node of the smiled `grid`, each at its forward —
    `forwards[expiry][tenor]` — under `spec`."""
def calibrate_sabr_with_atm(
    atm: RateVolSurface,
    atm_forwards: list[list[float]],
    cube: RateVolSurface,
    cube_forwards: list[list[float]],
    spec: SabrSpec,
) -> SabrFit:
    """Fits SABR on a dense ATM matrix with a sparse smile cube: ATM vol from
    the matrix at every node, rho and nu fitted at the cube's nodes and read
    onto the matrix's. Every cube node must be a matrix node."""
def calibrate_listed_vols(
    underlying: str,
    chains: list[OptionChain],
    *,
    quote: str,
    delta_convention: DeltaConvention | str = "forward",
    vega_weighted: bool = True,
    accept: float = 0.01,
    butterfly_free: bool = False,
) -> ListedVolFit:
    """Fits raw SVI and SSVI to `chains`, one per expiry, of options on
    `underlying` quoted in `quote`.

    Quotes that cannot be used are set aside with a reason; each expiry needs
    five usable strikes. `vega_weighted` weights quotes by vega and not equally.
    An expiry is accepted when its RMS volatility error is at most `accept`
    times its mean volatility; a poor fit is returned, not refused.
    `butterfly_free` keeps each raw SVI smile's density from going negative. It
    changes only a smile that has butterfly arbitrage, which then fits a little
    less closely."""
def sabr_implied_vol(
    formula: SabrFormula | str,
    forward: float,
    strike: float,
    expiry_years: float,
    alpha: float,
    beta: float,
    rho: float,
    nu: float,
    shift: float = 0.0,
) -> float:
    """One point of a SABR smile, in `formula`'s convention."""
def alpha_from_atm(
    formula: SabrFormula | str,
    forward: float,
    atm_vol: float,
    expiry_years: float,
    beta: float,
    rho: float,
    nu: float,
    shift: float = 0.0,
) -> float:
    """The alpha that reproduces `atm_vol` at `forward` under `formula`."""
def swaption_forwards(
    market: MarketContext,
    template: str | Template,
    expiries: list[Period | str],
    tenors: list[Period | str],
) -> list[list[float]]:
    """The forward swap rate per (expiry, tenor): the par rate of the swap
    `template` drafts starting each expiry after spot and running each tenor."""
def caplet_forwards(
    index: str,
    effective: datetime.date | str,
    termination: datetime.date | str,
    *,
    market: MarketContext,
    first_caplet_excluded: bool = True,
) -> tuple[list[float], list[list[float]]]:
    """Each caplet's expiry (years) and forward for the cap on the term
    `index`, filtered to the rows the caplet stripper strips."""
def strip_caplet_vols(
    index: str,
    effective: datetime.date | str,
    quotes: list[tuple[datetime.date | str, float]],
    *,
    market: MarketContext,
    vol_convention: VolConvention | str = "normal",
    strike: float | None = None,
    first_caplet_excluded: bool = True,
    scheme: StripScheme | str = "constant",
    tolerance: Tolerance | None = None,
    frequency: Frequency | Period | str | None = None,
) -> RateVolSurface:
    """Caplet vols from term cap quotes: `quotes` are `(termination, vol)` pairs
    ascending in termination, each the flat vol the cap from `effective` to that
    date is quoted at. The caplet vol is held constant between consecutive cap
    maturities and solved so each cap reprices its quote at `strike` — or at
    its own at-the-money rate when omitted. The surface carries one node per
    caplet fixing on the index tenor, so pinned with `with_cap_vols` every
    quoted cap reprices exactly. `scheme` is `constant` — one vol per interval
    between quoted maturities — or `per_caplet`, the caplet-by-caplet
    strip: the term vol curve linear in time through the quotes, read at each
    caplet's maturity, one caplet solved at a time; it needs `strike`. An
    overnight index needs `frequency`, the coupon frequency of the caps being
    stripped, and carries every caplet — an overnight cap's first coupon is not
    fixed at trade."""
def strip_caplet_smile(
    index: str,
    effective: datetime.date | str,
    terminations: list[datetime.date | str],
    strikes: list[float],
    vols: list[list[float]],
    *,
    market: MarketContext,
    vol_convention: VolConvention | str = "normal",
    first_caplet_excluded: bool = True,
    scheme: StripScheme | str = "constant",
    tolerance: Tolerance | None = None,
) -> RateVolSurface:
    """Caplet vols from a quoted cap matrix: `terminations` ascending, `strikes`
    ascending absolute rates, and `vols` one row of flat term vols per
    termination with one entry per strike. Each strike column is stripped on its
    own — a cap at one strike says nothing about a caplet at another — and the
    columns assemble into one surface carrying a smile, under which every quoted
    cap reprices."""
def interest_rate_cap_floor(
    index: str,
    effective: datetime.date | str,
    termination: datetime.date | str,
    *,
    notional: float,
    strike: float,
    kind: CapFloorKind | str = "cap",
    first_caplet_excluded: bool | None = None,
    frequency: Frequency | str | None = None,
) -> Instrument:
    """A cap or floor on a registered index: a strip of options on the index's
    own coupons generated forward from `effective`, struck at one rate. Each
    coupon projects as a swap leg's does — a regular period over the index's
    own window, a stub over its accrual — so a cap less a floor is the swap.
    `first_caplet_excluded` drops the first caplet. Left as `None` it follows
    the caplet volatility strippers, so a cap reprices on the surface
    stripped from its quote: a term index drops the first caplet, whose rate
    is fixed at trade — the market's term cap — and an overnight index keeps
    it, its first coupon still compounding. `True` or `False` states it. An overnight index needs `frequency`, the
    coupon frequency such as `"3M"`: each coupon then compounds the index's
    daily prints and its caplet is not known until the period ends, so it
    earns its accrual start plus a third of its accrual period in variance."""
def floating_rate_note(
    index: str,
    issue: datetime.date | str,
    maturity: datetime.date | str,
    *,
    quoted_margin: float,
    face: float,
    gearing: float | None = None,
    issuer: str | None = None,
    security_spread: str | None = None,
    outstanding: list[float] | None = None,
    cap: float | None = None,
    floor: float | None = None,
    day_count: DayCountFraction | str | None = None,
    accrual_calendar: Calendar | None = None,
    business_day_convention: BusinessDayConvention | str | None = None,
    projection: IborProjection | str = "index_tenor",
) -> Instrument:
    """A floating-rate note on a registered term index, its coupons projected
    as a swap leg's are (a regular period over the index's own window, a stub
    over its accrual). `outstanding` is a
    notional profile, one fraction of the face per coupon period starting at
    1 and never rising; omitted, the note is a bullet. `cap` and `floor` bound
    each coupon's rate, priced as caplets and floorlets on the note's own
    coupons off the currency's cap vol surface.

    `day_count`, `accrual_calendar` and `business_day_convention` state the
    note's own accrual terms where they differ from the index's: the coupon
    grid is generated on `accrual_calendar` under `business_day_convention`
    and each coupon counted under `day_count`. Each omitted is the
    index's; fixing dates stay the index's. `projection` is the window each
    coupon forwards over: `"index_tenor"` (the default) or `"accrual_period"`
    (the coupon's own accrual, a par coupon), as a swap template's
    float leg elects it."""
def inflation_linked_bond(
    currency: str,
    index: str,
    *,
    base_index: float,
    real_coupon: float,
    lag_months: int,
    frequency: Frequency | str,
    day_count: DayCountFraction | str,
    face: float,
    issue: datetime.date | str,
    maturity: datetime.date | str,
    redemption_floor: bool | None = None,
    issuer: str | None = None,
    security_spread: str | None = None,
    payment_calendar: Calendar | None = None,
    payment_convention: BusinessDayConvention | str = "FOLLOWING",
    outstanding: list[float] | None = None,
    accrual_calendar: Calendar | None = None,
    business_day_convention: BusinessDayConvention | str = "FOLLOWING",
    index_interpolation: IndexInterpolation | str | None = None,
) -> Instrument:
    """`index_interpolation` (`"Month"` or `"Interpolated"`) states how each
    index ratio observes the index inside the month (flat, or linear between
    month starts) on the coupon, where the index's registered convention is
    read otherwise. `payment_calendar` rolls the date each flow is paid and discounted on,
    under `payment_convention`. It moves neither the accrual nor the index
    observation, which is read at the accrual end — a coupon paid two days
    late for a holiday pays the same indexed amount.

    `accrual_calendar` rolls the accrual boundaries themselves under
    `business_day_convention` — issue, coupon dates and maturity — as
    `FixedRateBond.with_accrual_adjustment` does; each index observation is
    read at its rolled accrual end. The default accrues unadjusted.

    `outstanding` amortises the real twin, one fraction of the original face
    per coupon period as `FixedRateBond.with_amortisation` takes it; each
    paydown is indexed at its period's ratio and, under `redemption_floor`,
    floored at par."""

def bond_forward(
    bond: FixedRateBond,
    *,
    notional: float,
    strike: float,
    forward_date: datetime.date | str,
    settlement_date: datetime.date | str,
    repo_key: str,
    position: Position | str = "long",
    strike_basis: PriceBasis | str = "clean",
    coupon_discounting: CouponDiscounting | str = "repo",
) -> Instrument:
    """A forward on `notional` of `bond` at a `strike` quoted clean or dirty as
    `strike_basis` says (clean by default), financed on the repo curve under `repo_key`.
    Interim coupons are discounted as `coupon_discounting` says: `Repo` (default) or `Csa`.
    """
def bond_basket_total_return_swap(
    constituents: list[Mapping[str, Any]],
    *,
    notional: float,
    reset_schedule: list[datetime.date | str],
    repo_key: str | None = None,
    side: TotalReturnSide | str = "receiver",
    funding_margin: float | None = None,
    funding_index: str | None = None,
    funding_gearing: float | None = None,
    coupon_treatment: TrsCouponTreatment | str | None = None,
    coupon_payment_gap: int = 0,
    coupon_payment_calendar: str | None = None,
    reinvestment_horizon: ReinvestmentHorizon | str | None = None,
    reinvestment_rate: float | None = None,
    coupon_discounting: CouponDiscounting | str = "repo",
    funding_valuation: FundingValuation | str | None = None,
    funding_discounting: FundingDiscounting | str = "csa",
    subproduct: TrsFunding | str = "partially_funded",
    haircut: float | None = None,
    independent_amount: float = 0.0,
    funding_currency: str | None = None,
    fx_rate: float | None = None,
    fx_index: str | None = None,
    fx_settlement_days: int = 0,
    fx_calendar: str | None = None,
    reset_price_indices: list[str] | None = None,
    require_settlement_fixings: bool = False,
) -> Instrument:
    """A total return swap on a basket. Optional reset_price_indices name
    BOND-<name> clean-price series in constituent order. Set require_settlement_fixings
    to require published observations for cash paid between closes. A constituent is `{"bond", "weight",
    "initial_price"}`, with an optional `"repo_key"` to carry that bond on
    its own repo curve (a curve the market does not hold carries it on the
    package's), and an optional `"issuer"` whose credit the constituent's
    return is contingent on — its return pays only while the issuer survives
    and a default settles the depreciation at the market recovery."""
def bond_total_return_swap(
    bond: FixedRateBond,
    *,
    notional: float,
    initial_price: float,
    reset_schedule: list[datetime.date | str],
    repo_key: str | None = None,
    side: TotalReturnSide | str = "receiver",
    funding_margin: float | None = None,
    funding_index: str | None = None,
    funding_gearing: float | None = None,
    funding_notional: float | None = None,
    funding_rate: float | None = None,
    coupon_treatment: TrsCouponTreatment | str | None = None,
    coupon_payment_gap: int = 0,
    coupon_payment_calendar: str | None = None,
    reinvestment_horizon: ReinvestmentHorizon | str | None = None,
    reinvestment_rate: float | None = None,
    coupon_discounting: CouponDiscounting | str = "repo",
    funding_valuation: FundingValuation | str | None = None,
    funding_discounting: FundingDiscounting | str = "csa",
    subproduct: TrsFunding | str = "partially_funded",
    haircut: float | None = None,
    independent_amount: float = 0.0,
    funding_currency: str | None = None,
    fx_rate: float | None = None,
    fx_index: str | None = None,
    fx_settlement_days: int = 0,
    fx_calendar: str | None = None,
    reset_price_index: str | None = None,
    require_settlement_fixings: bool = False,
) -> Instrument:
    """A total return swap on `notional` of `bond` from `initial_price` — a
    **clean** price per 100 — resetting on `reset_schedule`. An optional
    reset_price_index names the BOND-<name> clean-price series. Set
    require_settlement_fixings to require published observations for cash
    paid between closes. The repo curve
    carries the bond. The funding leg accrues on `funding_notional`, or
    dirty value times (1 - haircut) without one. `funding_rate` fixes it at a
    rate, in place of a margin, a gearing and an index.
    Unnamed floating funding projects on the collateral curve.
    The partially_funded default posts the haircut up front and returns it
    at termination. The fully_funded receiver pays dirty value up front and
    receives the bond cash flows and remaining dirty value, with no financing
    leg. Coupons default to paid for fully funded trades, deferred otherwise.
    Paid coupons use a zero gap
    or a business-day gap on the supplied calendar (default WEEKDAYS).
    Reinvested coupons accrue to next_reset or maturity on repo, or at
    a fixed simple ACT/360 reinvestment_rate. Funding accrual affects only
    the funding leg. Fair margin always uses discounted cash flows.
    """
def equity_total_return_swap(
    equity: str,
    currency: str,
    *,
    quantity: float,
    initial_price: float,
    reset_schedule: list[datetime.date | str],
    side: TotalReturnSide | str = "receiver",
    funding_margin: float | None = None,
    funding_index: str | None = None,
    funding_gearing: float | None = None,
    funding_notional: float | None = None,
    funding_rate: float | None = None,
    dividend_payout_ratio: float = 1.0,
    accrual_compounding: AccrualCompounding | str | None = None,
    funding_lookback: int = 0,
) -> Instrument:
    """A total return swap on `quantity` shares of the equity `equity` from
    `initial_price` per share, resetting on `reset_schedule`. Valued on the
    period under way, accrued from its start, undiscounted: the shares at the quoted spot
    (`MarketContext.with_equity_spot`) against the period's start price, less
    the funding accrued, undiscounted. A later period starts from the
    `EQ-<name>` fixing at its reset; dividends published under `DIV-<name>`
    with ex-date in the period under way enter the return.
    The return pays `dividend_payout_ratio` of each dividend: one is the
    full dividend, `0.85` one net of a 15% withholding.
    `accrual_compounding` (`"Compounded"` or `"Simple"`) instead
    accumulates an overnight `funding_index`'s daily prints over the period,
    `funding_lookback` business days back, on the index's fixing calendar.
    """
def equity_basket_total_return_swap(
    constituents: list[Mapping[str, Any]],
    currency: str,
    *,
    reset_schedule: list[datetime.date | str],
    side: TotalReturnSide | str = "receiver",
    funding_margin: float | None = None,
    funding_index: str | None = None,
    funding_gearing: float | None = None,
    funding_notional: float | None = None,
    funding_rate: float | None = None,
    dividend_payout_ratio: float = 1.0,
    accrual_compounding: AccrualCompounding | str | None = None,
    funding_lookback: int = 0,
) -> Instrument:
    """`equity_total_return_swap` on a basket of `{"equity", "quantity",
    "initial_price"}` constituents, each on its own quoted spot, `EQ-<name>`
    fixings and `DIV-<name>` dividends. The funding notional defaults to the
    sum of quantity times initial price.
    The return pays `dividend_payout_ratio` of each dividend: one is the
    full dividend, `0.85` one net of a 15% withholding.
    `accrual_compounding` (`"Compounded"` or `"Simple"`) instead
    accumulates an overnight `funding_index`'s daily prints over the period,
    `funding_lookback` business days back, on the index's fixing calendar.
    """
def straddle(first: Instrument, second: Instrument) -> Instrument:
    """Two options of one strategy booked as one product — a straddle, or a
    strangle when the strikes differ: FX options on one pair or European
    swaptions in one currency. Worth the options' sum; `Instrument.implied_vol`
    quotes it on one flat vol, the way a straddle is quoted.
    Options of two strategies raise `ValueError`."""
def mortgage_pool(
    currency: str,
    start: datetime.date | str,
    *,
    original_months: int,
    remaining_months: int,
    original_balance: float,
    wac: float,
    pass_through: float,
    factor: float = 1.0,
    delay_days: int = 0,
    cpr: float | None = None,
    psa: float | None = None,
    frequency: Frequency | str = "1M",
    day_count: DayCountFraction | str | None = None,
    payment_calendar: str | None = None,
    payment_convention: BusinessDayConvention | str = "NONE",
    same_month: bool = False,
) -> Instrument:
    """Fixed-rate pass-through starting with original_balance times factor.
    Coupons and CPR are annual decimals. PSA is in percent (100 is standard).
    Supply one speed. Same-month pools require one extra month and repeat PSA age one.
    Use whole periods. Interest uses equal periods or day_count on unadjusted dates.
    Roll payments after delay_days using the calendar or weekends only.
    """
def mortgage_scenario(
    instrument: Instrument, *, cpr: float | None = None, psa: float | None = None
) -> Instrument:
    """Reproject the original terms with a new annual decimal CPR or PSA percent."""
def mortgage_cashflows(instrument: Instrument) -> Records:
    """Period balances, final-month CPR and SMM, interest and principal components."""
def mortgage_price_at_oas(
    instrument: Instrument,
    curve: DiscountCurve,
    spread: float,
    *,
    volatility: float = 0.0,
    margin: float = 0.0,
    response: float = 0.0,
) -> float:
    """Dirty price per 100 at a continuous ACT/365F spread. Rate volatility and refinance margin are annual decimals. Response adds CPR per unit of refinancing incentive."""

def mortgage_oas(
    instrument: Instrument,
    curve: DiscountCurve,
    price: float,
    *,
    volatility: float = 0.0,
    margin: float = 0.0,
    response: float = 0.0,
) -> float:
    """Solve the continuous ACT/365F spread at a dirty price per 100. The refinance incentive excludes the spread."""

def mortgage_oas_risk(
    instrument: Instrument,
    curve: DiscountCurve,
    spread: float,
    *,
    keys: list[float] | None = None,
    bump: float = 0.0001,
    volatility: float = 0.0,
    margin: float = 0.0,
    response: float = 0.0,
) -> Records:
    """Reprice at fixed OAS under parallel, key-year and refinance margin shocks. Bump is decimal."""

def mortgage_wal(instrument: Instrument, settlement: datetime.date | str) -> float:
    """Principal-weighted ACT/365F years to payment, excluding payments through settlement."""
def mortgage_price(
    instrument: Instrument, settlement: datetime.date | str, annual_yield: float
) -> float:
    """Dirty price per 100 of unpaid principal at a monthly-compounded annual decimal yield."""
def mortgage_yield(
    instrument: Instrument, settlement: datetime.date | str, price: float
) -> float:
    """Invert mortgage_price using ACT/365F to delayed payments strictly after settlement."""
def mortgage_sifma_price(
    instrument: Instrument, settlement: datetime.date | str, bond_equivalent: float
) -> float:
    """SIFMA clean price per 100 at a semiannual bond-equivalent yield."""
def mortgage_sifma_yield(
    instrument: Instrument, settlement: datetime.date | str, price: float
) -> float:
    """Semiannual bond-equivalent yield from a SIFMA clean price per 100."""
def mortgage_bond_equivalent_yield(monthly: float) -> float:
    """Convert an annual nominal monthly yield to a semiannual bond-equivalent yield."""
def mortgage_monthly_yield(bond_equivalent: float) -> float:
    """Convert a semiannual bond-equivalent yield to an annual nominal monthly yield."""
def money_market(
    schedule: Schedule,
    currency: str,
    *,
    kind: MoneyMarketKind | str,
    direction: MoneyMarketDirection | str,
    notional: float,
    rate: float | None = None,
    day_count: DayCountFraction | str,
    amortisation: Amortisation | str | None = None,
    outstanding: list[float] | None = None,
    index: str | None = None,
    spread: float = 0.0,
) -> Instrument:
    """A money-market trade over `schedule`: a `kind` of `"deposit"` or
    `"loan"`, the desk `direction="lend"`ing the cash or `"borrow"`ing it.
    `notional` is placed on the schedule's first date, interest at `rate` on
    `day_count` is paid at each period's end, and the principal is repaid on
    its last date. The schedule is the caller's, generated or written out date
    by date, so one coupon or many are the same call for either kind. Its legs
    are the drawdown and the servicing.
    `amortisation="Straight-Line"` repays `notional / n` at each of the `n`
    period ends, each period's interest on what is still outstanding;
    `"Annuity"` pays one level amount of interest and repayment each period,
    struck at `rate`. `outstanding` states the profile instead: the fraction of
    the first principal owed in each period, from `1.0`. A fall is repaid at
    the period's end and a rise is drawn then, so `[1.0, 0.75, 0.5]` amortises
    and `[1.0, 1.5, 2.0]` accretes; give one of the two.
    `index` (a registry code, term or overnight) plus `spread` floats the
    interest instead; give exactly one of `rate` and `index`.
    """
def credit_linked_money_market(money_market: Instrument, reference: str) -> Instrument:
    """A `money_market` trade valued on `reference` (the borrower's, or the
    deposit taker's): the servicing survival-weighted with recovery on the
    principal outstanding, the drawdown risk-free. A trade valued on a term
    index is a curve calibration instrument and is refused."""
def callable_money_market(
    money_market: Instrument,
    schedule: list[Mapping[str, Any]],
    reference: str | None = None,
    *,
    exercise: ExerciseStyle | str = "bermudan",
) -> Instrument:
    """A `money_market` trade with a `schedule` of rows `{"date", "price",
    "kind"}`, `kind` a `"call"` or a `"put"`:
    the borrower may prepay on a call, the lender demand repayment on a put, at
    `price` per 100 of the principal then outstanding plus the interest
    accrued (clean, the default) — valued on the currency's Hull-White
    lattice, exercised as `callable_bond` reads `exercise`. `reference` values it
    on that credit, as a credit-linked trade passed in already is. A floating
    trade exercises on its interest dates alone, Bermudan; its unfixed coupons
    ride the lattice's rate with the basis to its index held at today's
    forward."""
def fee(
    currency: str,
    payment_date: datetime.date | str,
    *,
    amount: float,
    csa: str | None = None,
    counterparty: Counterparty | None = None,
) -> Instrument:
    """A standalone fee: `amount` in `currency` on `payment_date`, positive
    received and negative paid — the way an upfront is attached to a
    structure. Discounted on the currency's cash collateral unless a CSA is
    stated: `csa`, a collateral currency (`"EUR"`) or the CSA's overnight
    index (`"EUR-ESTR"`), or `counterparty`, whose CSA it is — a USD fee under
    a EUR CSA discounts on `USD-CSA-EUR`, as a draft under the same CSA does.
    Stating both raises `ValueError`. Its cashflow table is one `Fee` row
    worth its `npv`."""
def basket_option(
    assets: list[dict[str, Any]],
    currency: str,
    *,
    expiry: datetime.date | str,
    kind: OptionKind | str,
    strike: float,
    payoff: str,
    correlations: list[list[float]],
    trigger: float | None = None,
) -> Instrument:
    """One European option. All assets fix and cash settle at expiry (Act/365F).
    Supply each name via with_equity_spot in payout currency per share or
    foreign unit. Each asset row has name, currency, weight (units), volatility
    (annual decimal) and yield_rate (continuous dividend or foreign rate).
    No conversion. Correlations are a symmetric positive semidefinite matrix
    of log-return correlations in row order, unit diagonal, entries in [-1,1].
    Flat vols, yields and correlations are fixed at construction.

    basket sums signed units without normalization and drops zero weights.
    best_of and worst_of take extrema of weighted prices. spread subtracts
    second from first. exchange is a zero-strike spread. correlation pays
    the option on the second only if the weighted first exceeds trigger
    (call) or falls below it (put). All except basket require positive units.
    General sums, extrema and spreads use 16,384 fixed antithetic pairs.
    Against quadrature, the two-asset regression tests allow 1.2% relative
    error for calls and 3.5% for a spread put at correlation 0.999.
    Sampling error can be larger for other inputs.
    The exchange and correlation prices use joint lognormal formulas."""

def equity_option(
    equity: str,
    currency: str,
    *,
    strike: float,
    expiry: datetime.date | str,
    kind: OptionKind | str,
    quantity: float = 1.0,
    barrier: float | None = None,
    barrier_kind: BarrierKind | str | None = None,
    rebate: float = 0.0,
    exercise: ExerciseStyle | str = "european",
    dividend_yield: float = 0.0,
    dividends: list[tuple[datetime.date | str, float]] = ...,
    grid: int = 200,
) -> Instrument:
    """A European `kind` (`call` or `put`) on `quantity` shares of the equity
    `equity`, struck at `strike` and expiring and paying on `expiry`:
    Black-Scholes on the dividend-free forward, off the market's quoted spot
    (`MarketContext.with_equity_spot`) and vol surface
    (`MarketContext.with_equity_vols`). A negative quantity is short.
    `barrier` and `barrier_kind` together add a single continuously monitored
    barrier, priced analytically or by finite differences for future cash
    dividends. The `rebate` is paid per
    share by a knock-in that never knocks in (at expiry) or a knock-out on the
    hit. Barrier carry uses a continuous yield and optional dated cash dividends.
    A spot already through the barrier is refused.
    `exercise="american"` values it exercisable on any day to expiry, by
    Barone-Adesi–Whaley; a barrier option is European.
    """
def fit_bond_curve(
    reference: datetime.date | str,
    quotes: list[tuple[FixedRateBond, float]],
    form: FittedFormKind | str = "nelson_siegel",
    weights: FitWeights | str = "inverse_duration",
    basis: int = 3,
    knots: list[float] | None = None,
) -> tuple[DiscountCurve, list[BondFitRow]]:
    """Fit a parametric discount curve to a bond universe.

    A **smoother**, not a repricer: a handful of parameters over many bonds
    cannot reproduce every price and is not meant to. The rows returned beside
    the curve are what say how far it misses — use `calibrate` when exactness
    matters.

    `form` is `nelson_siegel`/`ns`, `svensson`/`nss`,
    `exponential_splines`/`splines` (which reads `basis`), or
    `cubic_b_splines`/`b_splines` (which reads `knots`, in years, at least
    eight; one coefficient is pinned so the curve is one at the origin, leaving
    `len(knots) - 5` free). `weights` is
    `inverse_duration`/`duration` or `equal`; the choice changes the answer.

    Raises `CalibrationError` if the universe cannot determine the form, the
    solve does not converge, or — for either splines form — the fitted curve
    is not a discount curve across the horizon.
    """

def calibrate(
    reference: datetime.date | str,
    calibration_instruments: list[tuple[datetime.date | str, Instrument, float] | CalibrationInstrument],
    *,
    discount: DiscountCurve | None = None,
    market: MarketContext | None = None,
    interpolation: Interpolation | str = "loglinear",
    tolerance: Tolerance | None = None,
) -> Calibration:
    """Fits a curve to the target value of each calibration instrument.
    Pass a calibration instrument or a par tuple `(pillar_date, instrument, quote)`.
    """
def calibrate_jointly(
    reference: datetime.date | str,
    curves: list[tuple[str | list[str], list[tuple[datetime.date | str, Instrument, float] | CalibrationInstrument]]],
    *,
    market: MarketContext | None = None,
    interpolation: Interpolation | str = "loglinear",
    tolerance: Tolerance | None = None,
) -> JointCalibration:
    """Solves several curves together: `curves` are `(roles, calibration_instruments)` pairs, a
    role spelled as a risk row spells a curve (`"discount(EUR)"`,
    `"projection(EUR-EURIBOR-3M)"`), one or a list.
    """
def calibrate_survival_density(
    reference: datetime.date | str,
    calibration_instruments: list[tuple[datetime.date | str, Instrument, float] | CalibrationInstrument],
    *,
    discount: DiscountCurve,
    recovery: float | None = None,
    market: MarketContext | None = None,
    day_count: DayCountFraction | str = "ACT/365.FIXED",
    tolerance: Tolerance | None = None,
    cds_config: IsdaCdsConfig | None = None,
) -> CalibratedSurvival:
    """A default-density survival curve calibrated to CDS quotes, the first
    segment flat, with the same calibration instruments and refit method as the hazard form."""
def calibrate_smoothed(
    reference: datetime.date | str,
    calibration_instruments: list[tuple[datetime.date | str, Instrument, float] | CalibrationInstrument],
    *,
    smoothness: float,
    discount: DiscountCurve | None = None,
    market: MarketContext | None = None,
    interpolation: Interpolation | str = "loglinear",
    tolerance: Tolerance | None = None,
) -> SmoothedCalibration:
    """A global fit under `interpolation`, trading repricing error for the
    smoothness of the pillar log discount factors. Any scheme that reports
    adjoints is accepted; a limiter scheme raises `CalibrationError` with its
    own reason."""
def calibrate_base_correlation(
    discount: DiscountCurve,
    survival: SurvivalCurve,
    tranches: list[Instrument],
    recovery: float | None = None,
    tolerance: Tolerance | None = None,
) -> CalibratedBaseCorrelation:
    """Calibrates a base-correlation curve from a contiguous capital structure of
    `cdo_tranche(...)` instruments, each carrying its own quote, on the index's
    `discount` and `survival` curves. `recovery` is the index's market
    recovery; a tranche that fixes its own needs none.
    """
def calibrate_cross_currency(
    reference: datetime.date | str,
    calibration_instruments: list[tuple[datetime.date | str, Instrument, float] | CalibrationInstrument],
    *,
    pay_discount: DiscountCurve,
    pay_projection: DiscountCurve,
    recv_projection: DiscountCurve | None,
    market: MarketContext | None = None,
    interpolation: Interpolation | str = "loglinear",
    tolerance: Tolerance | None = None,
) -> Calibration:
    """Calibrates the discount curve of the calibration instruments' **receive leg under its
    collateral** — EUR under a USD CSA from EUR/USD basis swaps, TRY under USD
    from fixed-float swaps — from `CalibrationInstrument`s or `(pillar, instrument, basis)`
    triples, against the pay leg's discount and projection curves and the
    receive leg's projection where it floats; `recv_projection=None` is for a
    fixed receive leg, which projects nothing and needs no domestic curve. The
    FX spot comes from `market`.
    """
def calibrate_inflation(
    reference: datetime.date | str,
    calibration_instruments: list[tuple[datetime.date | str, Instrument, float] | CalibrationInstrument],
    *,
    discount: DiscountCurve | None,
    market: MarketContext | None = None,
    level_interpolation: LevelInterpolation | str = "linear",
    day_count: DayCountFraction | str = "ACT/365.FIXED",
    tolerance: Tolerance | None = None,
) -> CalibratedInflation:
    """Calibrates an inflation curve from `(pillar, instrument, quote)` calibration instruments of
    zero-coupon inflation swaps — the pillar at each swap's lagged observation
    — discounted on `discount`, reading the base fixings from `market`.

    `discount` may be `None` when every calibration instrument is a zero-coupon inflation swap:
    its one payment's discount factor cancels in the fair rate, so any nominal
    curve solves the same levels. A year-on-year calibration instrument needs the curve.
    """
def calibrate_survival(
    reference: datetime.date | str,
    calibration_instruments: list[tuple[datetime.date | str, Instrument, float] | CalibrationInstrument],
    *,
    discount: DiscountCurve,
    recovery: float | None = None,
    market: MarketContext | None = None,
    day_count: DayCountFraction | str = "ACT/365.FIXED",
    tolerance: Tolerance | None = None,
    cds_config: IsdaCdsConfig | None = None,
) -> CalibratedSurvival:
    """Calibrates an ISDA survival curve from `(maturity, instrument, spread)`
    calibration instruments of spread-quoted credit default swaps, discounted on an already-built
    `discount` curve. `recovery` is the entity's market recovery; a contract
    that fixes its own needs none.
    """
def fra_settlement(instrument: Instrument, market: MarketContext) -> float:
    """The FRA's settlement amount — the discounted difference between the
    projected and the struck rate on the notional.
    """
def futures_convexity(instrument: Instrument, market: MarketContext) -> float:
    """The future's convexity adjustment as a rate: its futures rate less the
    forward rate of the same contract with no adjustment."""
def futures_price(instrument: Instrument, market: MarketContext) -> float:
    """The future's fair price, `100 − rate`, convexity-adjusted as the contract
    says.
    """
def cms_swap(
    template: str | Template,
    tenor: Period | str,
    schedule: Schedule,
    day_count: DayCountFraction | str,
    *,
    notional: float,
    other: Leg,
    gearing: float = 1.0,
    spread: float = 0.0,
    mean_reversion: float = 0.01,
    direction: Direction | str = "receive",
    cap: float | None = None,
    floor: float | None = None,
    call: tuple[float, float | None, bool] | None = None,
    put: tuple[float, float | None, bool] | None = None,
    naked: bool = False,
    gap: float = 1e-4,
) -> Instrument:
    """A CMS swap: a leg paying the CMS rate of the swap index `template` at
    `tenor` each period of `schedule` — fixing in advance, geared and spread,
    accruing on `day_count` — against `other` on the opposite side, the
    linear TSR convexity adjustment taken at `mean_reversion`."""
def cms_rate(
    template: str | Template,
    tenor: Period | str,
    fixing_date: datetime.date | str,
    payment_date: datetime.date | str,
    *,
    market: MarketContext,
    mean_reversion: float = 0.01,
) -> tuple[float, float]:
    """The CMS rate on the swap index `template` at `tenor`, fixing on
    `fixing_date` and paid on `payment_date`: the index swap's forward and the rate
    convexity-adjusted by the linear terminal swap rate model at
    `mean_reversion`, as `(forward, rate)`."""
def cms_coupon_rate(
    template: str | Template,
    tenor: Period | str,
    fixing_date: datetime.date | str,
    payment_date: datetime.date | str,
    *,
    market: MarketContext,
    mean_reversion: float = 0.01,
    gearing: float = 1.0,
    spread: float = 0.0,
    cap: float | None = None,
    floor: float | None = None,
    call: tuple[float, float | None, bool] | None = None,
    put: tuple[float, float | None, bool] | None = None,
    naked: bool = False,
    gap: float = 1e-4,
) -> float:
    """What one CMS coupon still to fix pays, as a rate: `gearing·CMS +
    spread` with a collar or a digital on it, spelled as `Leg.with_digital`
    spells one; replicated off the swaption smile under linear TSR."""
def cms_spread_coupon_rate(
    template: str | Template,
    tenor: Period | str,
    minus_tenor: Period | str,
    fixing_date: datetime.date | str,
    payment_date: datetime.date | str,
    *,
    market: MarketContext,
    correlation: float | str,
    mean_reversion: float = 0.01,
    gearing: float = 1.0,
    spread: float = 0.0,
    cap: float | None = None,
    floor: float | None = None,
    call: tuple[float, float | None, bool] | None = None,
    put: tuple[float, float | None, bool] | None = None,
    naked: bool = False,
    gap: float = 1e-4,
) -> float:
    """What one CMS spread coupon still to fix pays, as a rate, with a collar or
    a digital on the spread; Bachelier on a normal surface, Brigo-Mercurio on
    a lognormal one."""
def cms_spread_option(
    template: str | Template,
    tenor: Period | str,
    minus_tenor: Period | str,
    fixing_date: datetime.date | str,
    payment_date: datetime.date | str,
    *,
    market: MarketContext,
    correlation: float | str,
    strike: float,
    kind: OptionKind | str,
    mean_reversion: float = 0.01,
) -> float:
    """An option on the spread of two CMS rates, `CMS(tenor) − CMS(minus_tenor)`,
    as a rate: a call pays `(S₁ − S₂ − strike)⁺`, a put `(strike − S₁ + S₂)⁺`;
    `correlation` is a number or ``"Market"``. What a collar on
    `cms_spread_coupon_rate` adds over the plain spread."""
def cms_option(
    template: str | Template,
    tenor: Period | str,
    fixing_date: datetime.date | str,
    payment_date: datetime.date | str,
    *,
    market: MarketContext,
    strike: float,
    kind: OptionKind | str,
    mean_reversion: float = 0.01,
) -> float:
    """A CMS caplet (`kind="Call"`) or floorlet at `strike`, as a rate:
    replicated off the swaption smile under linear TSR at `mean_reversion`."""
def fair_forward_rate(instrument: Instrument, market: MarketContext) -> float:
    """The forward rate covered interest parity implies for an FX forward."""
def trs_fair_margin(instrument: Instrument, market: MarketContext) -> float:
    """The funding margin that values a bond total return swap at zero."""
class RepoMargin:
    """A repo's margin position against a market."""

    @property
    def exposure(self) -> float:
        """What the cash lender is owed today: the cash and its accrued interest."""
    @property
    def collateral_value(self) -> float:
        """The collateral's value on the margin basis."""
    @property
    def required(self) -> float:
        """The collateral the exposure calls for."""
    @property
    def excess(self) -> float:
        """`collateral_value - required`: negative is a margin call."""
    @property
    def haircut(self) -> float:
        """The haircut the collateral covers the exposure with today."""

def trs_settlement_fixings(
    instrument: Instrument, start: datetime.date | str, end: datetime.date | str
) -> list[tuple[str, datetime.date]]:
    """Named price, FX and funding observations for TRS cash paid in (start, end]."""
def trs_funding(instrument: Instrument, *, mtm_move: float = 0.0) -> dict[str, float]:
    """Opening funding and collateral. independent_amount is a fraction of funding.
    cash_out is fixed at inception. exposure adds mtm_move, the signed
    cumulative MTM change since inception in funding currency, to cash_out."""
def substitute_repo_collateral(
    instrument: Instrument, *, collateral: FixedRateBond, face: float, repo_key: str | None = None
) -> Instrument:
    """Replace the collateral of a classic repo without resizing the cash leg."""
def tri_party_allocation(instrument: Instrument, market: MarketContext) -> Records:
    """Mark each tri-party holding at its dirty price, before and after haircut."""
def reallocate_repo(
    instrument: Instrument, allocation: list[tuple[FixedRateBond, float, float]]
) -> Instrument:
    """Replace the full tri-party basket while preserving the cash leg."""
def repo_margin_call(
    instrument: Instrument, market: MarketContext, *, price: float | None = None,
    balance: float = 0.0, pending: float = 0.0, threshold: float = 0.0,
    minimum_transfer: float = 0.0,
) -> dict[str, float]:
    """Compute a two-way cash call in funding currency. Positive transfers are receipts."""
def terminate_repo(instrument: Instrument, end: datetime.date | str) -> Instrument:
    """Return a dated repo with the agreed business-day end. The original stays open."""
def repo_margin(
    instrument: Instrument, market: MarketContext, *, price: float | None = None
) -> RepoMargin:
    """A repo's margin position against `market`: `exposure`,
    `collateral_value` on the margin basis, `required`, `excess` (negative is a
    call) and `haircut`. The collateral is priced off its curves, or at `price`
    per 100."""
def package_par_rate(instrument: Instrument, market: MarketContext) -> float:
    """The fixed decimal rate that zeros the repo's full package, including
    retained coupons. Available on or before opening. The instrument's
    `par_rate` quotes the cash leg alone."""
def package_value(instrument: Instrument, market: MarketContext) -> float:
    """A repo's value with its collateral: the cash leg plus the bond received,
    less the bond returned at its repo forward, less — classic — the coupons
    manufactured back. A cross-currency repo's foreign bond is valued on its
    own currency's curve and converted at spot."""
def callable_oas(instrument: Instrument, market: MarketContext, clean_price: float) -> float:
    """The option-adjusted spread at which the callable's clean price is
    `clean_price`. A callable loan is quoted per 100 of its outstanding, once
    drawn and without a credit tag.

    The spread is a decimal, continuously compounded parallel shift of the
    discounting: multiply by 10,000 for basis points.
    """
class LatticeMoments:
    """A callable bond's price and its first two sensitivities to a parallel
    continuous shift of its discounting, from one lattice pass. The effective
    measures are ratios of the three, so a caller wanting duration, convexity
    and DV01 together prices once."""

    @property
    def clean_price(self) -> float:
        """The clean price per 100 of face."""
    @property
    def first(self) -> float:
        """The first derivative of the price to the shift."""
    @property
    def second(self) -> float:
        """The second derivative of the price to the shift."""
    def effective_duration(self) -> float:
        """Effective duration: `-first / clean_price`. "Effective" because the exercise
        decision moves with the shift, so this is not the yield duration."""
    def effective_convexity(self) -> float:
        """Effective convexity: `second / clean_price`. Negative where the call binds."""
    def effective_dv01(self) -> float:
        """Effective DV01 per 100 of face: the price change for a one-basis-point
        parallel shift."""

def effective_risk(
    instrument: Instrument, market: MarketContext, oas: float = 0.0
) -> LatticeMoments:
    """The callable's effective duration, convexity and DV01, from one lattice pass.

    "Effective" because the exercise decision moves with the shift: a callable's
    cashflows depend on rates, so this is not its yield duration. The three are
    returned together because the core needs one lattice pass for all of them.

    Not the sum of the bond's risk ladder — that sum weights each pillar by what
    the curve family stores, while this shifts the discounting itself.

    Returned as a ``LatticeMoments`` for price ``P`` and a parallel
    continuous shift ``s`` of the discounting at the decimal ``oas``: read
    ``effective_duration()``, ``effective_convexity()`` and
    ``effective_dv01()`` off it. Duration
    is ``-P'/P`` in years and convexity is ``P''/P``. DV01 is the fall in price
    per 100 face for a one-basis-point rise, so it is positive when the price
    falls as rates rise.
    """

def bond_z_spread(
    bond: FixedRateBond,
    market: MarketContext,
    price: float,
    price_basis: PriceBasis | str = "clean",
    security_spread: str | None = None,
) -> float:
    """The flat continuous spread over the market's discounting that reprices
    the quote, as a decimal: multiply by 10,000 for basis points.

    ``price_basis`` is ``clean`` or ``dirty``; one name serves both, since the two
    quotes differ only by the accrued interest.

    ``security_spread`` names a spread key already pinned on the market.
    Solving without one and then pinning the result under a key reproduces the
    quote exactly: read back through that key, the residual spread is zero.
    """

class MarketBond:
    """A bond on one dated market, resolved by any of its identifiers, with the
    discount curve of its currency and its price fetched from the market's
    data source where the market lacked them. Built by
    `MarketContext.bond(id)` and `MarketContext.bonds(ids)`.

    Every reading is taken at the market's date from the held price, with no
    argument: `clean`, `dirty`, `accrued`, `settlement`, `yield_()`,
    `yield_to_maturity()`, `z_spread()`, `dv01()`, `modified_duration()`,
    `macaulay_duration()`, `convexity()`, and for a bond whose specification
    states a call, `call_date`, `yield_to_call()` and `yield_to_worst()`.
    Each equals the function it wraps called with this bond's price and
    settlement. The bond is the bullet to maturity: its calls are read only
    by the call yields and by `yield_()`, the yield the street quotes, which
    is the yield to worst. `with_price(clean)` gives the same bond at another price."""

    @property
    def identifier(self) -> str:
        """The security's canonical identifier."""
    @property
    def spec(self) -> BondSpec:
        """The security's specification."""
    @property
    def bond(self) -> FixedRateBond:
        """The bond: the bullet to maturity."""
    @property
    def market(self) -> MarketContext:
        """The market the readings are taken on: the one asked of, holding
        whatever was fetched for this bond."""
    @property
    def as_of(self) -> datetime.date:
        """The market's date."""
    @property
    def settlement(self) -> datetime.date:
        """The date a trade on the market's date settles on."""
    @property
    def accrued(self) -> float:
        """The coupon accrued at settlement, per 100 of the face then alive."""
    @property
    def clean(self) -> float:
        """The clean price at settlement, per 100 of the face then alive: a
        sinking-fund bond's quoting basis, and per 100 face for a bullet."""
    @property
    def dirty(self) -> float:
        """The dirty price at settlement, per 100 of the face then alive: clean
        plus accrued."""
    @property
    def call_date(self) -> datetime.date | None:
        """The earliest issuer call after settlement, or `None` for a bond with
        none."""
    def quoted_yield(self) -> float:
        """The yield the street quotes, a decimal on the security's own yield
        convention: the yield to worst. For a bond with a call after
        settlement, the lowest yield over its calls and maturity; for a bond
        with none, the yield to maturity. `FixedRateBond.yield_` is the
        other reading: the yield a price you state implies."""
    def yield_to_maturity(self) -> float:
        """The yield to maturity, a decimal on the security's own yield
        convention, whatever the bond's calls. The risk readings and the swap
        spreads are taken at it."""
    def z_spread(self) -> float:
        """The flat continuous spread over the discount curve of the bond's
        currency at which its flows reprice its price: the spread its quote
        pinned."""
    def dv01(self) -> float:
        """DV01 per 100 face at the yield to maturity."""
    def modified_duration(self) -> float:
        """Modified duration at the yield to maturity."""
    def macaulay_duration(self) -> float:
        """Macaulay duration at the yield to maturity."""
    def convexity(self) -> float:
        """Convexity at the yield to maturity."""
    def index_ratio(self) -> float:
        """An inflation-linked bond's index ratio at settlement: its reference
        index over its base index. Raises `ValueError` for a nominal bond and
        `MissingMarketInputError` naming the index and month of a missing
        print."""
    def nominal_dirty(self) -> float:
        """An inflation-linked bond's dirty price in nominal terms: the real
        dirty price times the index ratio."""
    def nominal_accrued(self) -> float:
        """An inflation-linked bond's accrued interest in nominal terms: the
        real accrued times the index ratio."""
    def yield_to_call(self) -> float:
        """The yield to the earliest call after settlement. Raises `ValueError`
        naming the identifier for a bond with no call."""
    def yield_to_worst(self) -> tuple[datetime.date, float]:
        """The lowest yield over maturity and every call after settlement, as
        `(date, yield)`; for a bond with no call, the yield to maturity dated
        on the maturity."""
    def i_spread(self, template: str | Template | None = None) -> float:
        """The yield to maturity less the par rate of the reference swap from
        its spot date to the bond's maturity: the street spread to swaps. The
        par rate is restated on the compounding of the bond's yield first, so
        a semi-annual USD yield is set against the annual SOFR OIS rate
        restated semi-annually; the day count is not converted. The swap is `template` when named, else
        the reference swap of the bond's currency (SOFR OIS for USD, the swap
        against 6M EURIBOR for EUR). Raises `ValueError` for a currency with
        no reference swap or an unregistered template."""
    def asset_swap_spread(self, template: str | Template | None = None) -> float:
        """The par-par asset-swap spread: the spread over the reference swap's
        floating index that values a package bought at the clean price plus
        the coupon accrued to the swap's spot date at zero. Over SOFR for USD
        and over 6M EURIBOR for EUR, where the z-spread is over the discount
        curve, so for a EUR bond the two differ by the EURIBOR basis. The
        swap is `template` when named. Raises as `i_spread`."""
    def with_price(self, clean: float) -> MarketBond:
        """The same bond at `clean`: its market holding `clean` as the quote and
        every reading taken from it. This handle is unchanged."""
    def readings(self) -> Records:
        """Every reading as one table row: `id`, `as_of`, `settlement`,
        `clean`, `dirty`, `accrued` (the three prices per 100 of the face
        alive at settlement), `yield` (`yield_()`, to worst),
        `yield_to_maturity`, `z_spread`, `dv01`, `modified_duration`,
        `macaulay_duration`, `convexity`, `call_date`, `yield_to_call`,
        `worst_date`, `yield_to_worst`, `i_spread` and `asset_swap_spread`. A bond with no call has an empty `call_date` and a
        `yield_to_call` of NaN; a bond whose currency has no reference swap
        has both swap spreads NaN."""
    def __repr__(self) -> str: ...

def bond_readings(bonds: list[MarketBond]) -> Records:
    """The readings of every bond in `bonds`, one row each in order, as
    `MarketBond.readings` spells a row."""

class YieldMoments:
    """A bond's dirty price and its first two yield derivatives at one yield;
    every yield-space measure is a reading of the three."""

    @property
    def dirty_price(self) -> float:
        """The dirty price per 100 face."""
    @property
    def first(self) -> float:
        """`∂P/∂y`."""
    @property
    def second(self) -> float:
        """`∂²P/∂y²`."""
    def modified_duration(self) -> float:
        """Modified duration `−P′/P`."""
    def convexity(self) -> float:
        """Convexity `P″/P`."""
    def dv01(self) -> float:
        """DV01 per 100 face."""
    def yield_sensitivity(self) -> float:
        """`∂y/∂P`, the implicit-function derivative `1/P′`."""
    def money_duration(self, face: float) -> float:
        """Money duration at a stated face."""
    def money_dv01(self, face: float) -> float:
        """DV01 in money at a stated face."""

def pv_weighted_time(
    flows: list[tuple[float, float]],
    yield_: float,
    yield_convention: YieldConvention | str = "Default",
    day_count: DayCountFraction | str | None = None,
) -> float:
    """The PV-weighted mean time of `(years, amount)` flows at a yield: Macaulay
    duration in yield space, spread duration in curve space. `default` reads as
    annual, since bare flows carry no frequency."""

def curve_yield_at(
    curve: DiscountCurve,
    date: datetime.date | str,
    yield_convention: YieldConvention | str = "Default",
    day_count: DayCountFraction | str | None = None,
) -> float:
    """The curve's zero rate to `date` on `yield_convention` — the reference yield an
    I-spread reads; zero at or before the reference date."""

def risky_value(
    flows: list[tuple[datetime.date | str, float]],
    face: float,
    maturity: datetime.date | str,
    discount: DiscountCurve,
    survival: SurvivalCurve,
    recovery: float,
    default_from: datetime.date | str,
) -> float:
    """The survival-weighted value of the flows plus recovery of `face` on
    default, integrated over quarter-long intervals from `default_from`."""

def bond_spread_over_curve(
    bond: FixedRateBond,
    reference: DiscountCurve,
    dirty_price: float,
    settlement: datetime.date | str,
    yield_convention: YieldConvention | str = "Default",
    day_count: DayCountFraction | str | None = None,
) -> float:
    """The bond's yield over a reference curve's zero rate at its maturity.

    A government curve gives the G-spread, a swap curve the I-spread; the two
    measures are this one kernel with different references.
    """

def hull_white_convexity_bias(
    futures_price: float, t: float, maturity: float, sigma: float, mean_reversion: float
) -> float:
    """The Hull-White convexity bias: the futures rate less the forward
    under Hull-White."""
def structured_note(
    leg: Leg,
    *,
    face: float,
    issuer: str | None = None,
    security_spread: str | None = None,
) -> Instrument:
    """A structured note: `leg`, received, and `face` redeemed at its last
    payment date, discounted on the leg's key. `issuer` — the credit identity spelled `ENTITY/SENIORITY/DOCCLAUSE/CCY` — tags it to that
    name's credit (survival-weighted, recovery of face per coupon period);
    `security_spread` composes the spread pinned under that key onto its
    discounting, the coupons still projecting spread-free."""
def note_dirty_price(instrument: Instrument, market: MarketContext) -> float:
    """A structured note's value per 100 of face."""
def note_z_spread(instrument: Instrument, market: MarketContext, dirty_price: float) -> float:
    """The flat continuous spread over a structured note's discounting that
    reprices `dirty_price` per 100, its coupons projected spread-free."""
def yield_convention_status() -> Records:
    """The vendor calc methods' convention status, one row per registered code:
    `code`, `name`, `status` (`"pinned"` or `"pending"`) and `outstanding`
    (what a pending code awaits, empty when pinned)."""
def frn_discount_margin(instrument: Instrument, market: MarketContext, quoted_clean: float) -> float:
    """The note's **discount margin** at a quoted clean price: the flat continuous
    spread on the discounting that reprices the quote, as a decimal: multiply
    by 10,000 for basis points.
    """
def frn_simple_margin(
    instrument: Instrument, quoted_clean: float, settlement: datetime.date | str
) -> float:
    """The note's **simple margin** at a quoted clean price — the closed-form
    shortcut to the discount margin. No curve, no projection, no solve.
    """
def frn_spread_duration(instrument: Instrument, market: MarketContext) -> float:
    """The note's **spread duration**: its sensitivity to a flat continuous
    overlay on the discounting, and its dominant risk. In years.
    """
def pik_capitalisations(instrument: Instrument) -> Records:
    """Every capitalisation on a payment-in-kind bond's life, in order: the date
    the coupon would have paid, the rate and year fraction it accrued at, the
    face entering and leaving the period, and the amount rolled into principal.

    A capitalisation is not a cash flow, which is why a PIK bond's
    `cashflow_records` refuses: it pays once, at maturity. This is the table
    the accretion is reconstructable from.
    """
def settlement_date(instrument: Instrument, trade_date: datetime.date | str) -> datetime.date:
    """The date a payment-in-kind bond traded on `trade_date` settles on: its
    settlement lag walked from it, never before issue."""
def pik_accreted_face(instrument: Instrument, date: datetime.date | str) -> float:
    """A payment-in-kind bond's accreted face on `date`: its par face grown by
    every capitalisation on or before it.
    """
def pik_accreted_redemption(instrument: Instrument) -> float:
    """A payment-in-kind bond's one cash flow per 100 of par face: its redemption,
    accreted to maturity.
    """
def yield_to_call(
    instrument: Instrument,
    dirty_price: float,
    date: datetime.date | str,
    settlement: datetime.date | str,
    yield_convention: YieldConvention | str = "Default",
    day_count: DayCountFraction | str | None = None,
) -> float:
    """The yield to the callable's exercise on `date`, at a dirty price.

    A make-whole redemption depends on a curve, so it has no curve-free yield:
    that raises rather than returning a non-finite number.
    """
def yield_to_worst(
    instrument: Instrument,
    dirty_price: float,
    settlement: datetime.date | str,
    yield_convention: YieldConvention | str = "Default",
    day_count: DayCountFraction | str | None = None,
) -> tuple[datetime.date, float]:
    """The lowest yield over maturity and every remaining exercise date, with
    the date attaining it. The yield is a decimal (0.05 is 5%) and
    `dirty_price` is per 100 face."""
def yield_to_maturity_scenario(
    instrument: Instrument,
    dirty_price: float,
    settlement: datetime.date | str,
    yield_convention: YieldConvention | str = "Default",
    day_count: DayCountFraction | str | None = None,
) -> float:
    """The callable's **yield to maturity scenario** at a dirty price: the yield
    of the redemption at par on the maturity date — the scenario
    `yield_to_worst` ranks the exercise dates against."""
def clean_price_at_oas(instrument: Instrument, market: MarketContext, oas: float) -> float:
    """The callable's clean price at an option-adjusted spread; a callable
    loan's per 100 of its outstanding."""
class CdsOptionValue:
    """A single-name knockout CDS option under Black's model on the forward
    spread."""

    @property
    def npv(self) -> float:
        """The option's value in money on the underlying's notional: the annuity
        times Black on the forward spread."""
    @property
    def forward(self) -> float:
        """The forward CDS spread: the underlying's protection over its annuity."""
    @property
    def annuity(self) -> float:
        """The forward risky annuity, survival-weighted from the valuation date,
        which is what knocks the option out on a default before expiry."""

def cds_option_value(
    instrument: Instrument,
    expiry: datetime.date | str,
    *,
    strike: float,
    vol: float,
    side: Side | str,
    market: MarketContext,
    position: Position | str = "long",
) -> CdsOptionValue:
    """A single-name knockout CDS option on the CDS it exercises into, under
    Black on the forward spread: a ``CdsOptionValue`` holding the value, the
    forward spread and the forward annuity.
    ``kind`` is a payer (the right to pay the strike spread, buying protection)
    or a receiver (the right to receive it); ``position="short"`` is the seller, its
    value negated."""
class IndexIntrinsic:
    """An index CDS measured against its constituents."""

    @property
    def npv(self) -> float:
        """The replicating portfolio's value: each constituent's single-name
        contract on the index's terms, valued on its own curve and weighted by
        its share of the original index notional."""
    @property
    def spread(self) -> float:
        """The constituents' par spreads weighted by their risky annuities: the
        spread the index would trade at with no basis."""

def cds_option_implied_vol(
    instrument: Instrument,
    expiry: datetime.date | str,
    *,
    strike: float,
    premium: float,
    side: Side | str,
    market: MarketContext,
) -> float:
    """Annual Black volatility from the long knockout CDS option premium in currency."""
def tranche_correlation_risk(instrument: Instrument, market: MarketContext) -> tuple[float, float]:
    """Signed NPV delta and gamma per unit parallel shift of base correlations."""
def cds_jump_to_default(instrument: Instrument, market: MarketContext) -> float:
    """Signed currency change on immediate default at step-in, excluding additional accrual."""
def index_intrinsic(
    instrument: Instrument,
    constituents: list[tuple[str, float]],
    market: MarketContext,
) -> IndexIntrinsic:
    """An index CDS against its constituents: (intrinsic value, intrinsic
    spread). Each constituent is a full `ENTITY/SENIORITY/DOCCLAUSE` spelling
    or a bare entity on the index family's standard tier and clause, valued on
    its curve in the index's currency; weights are shares of the original
    index notional."""
def after_credit_event(
    instrument: Instrument, reference: str, weight: float, auction_recovery: float, event_date: datetime.date | str
) -> tuple[Instrument, IndexSettlement | TrancheSettlement]:
    """An index CDS or a CDO tranche after a credit event: the index
    re-versioned with an IndexSettlement, or the tranche eroded from the
    bottom and written down from the top, on the surviving pool, with a
    TrancheSettlement."""
def on_the_run(family: CreditIndexFamily | str, date: datetime.date | str) -> int:
    """The series of `family` on the run on `date`."""
def series_roll(family: CreditIndexFamily | str, series: int) -> datetime.date:
    """The nominal date `series` of `family` rolls on: the family's roll day of
    March or September (the 20th; the 27th for `"CDX.NA.HY"`)."""
def series_maturity(family: CreditIndexFamily | str, series: int, tenor: Period | str) -> datetime.date:
    """The maturity of `series` of `family` at `tenor`, a whole number of years
    (`"5Y"`): the 20th of June
    or December, kept off the run."""
def index_skew(
    instruments: list[Instrument],
    constituents: list[tuple[str, float]],
    market: MarketContext,
) -> IndexSkew:
    """The skew that makes an index's constituents reprice it: index CDS at
    strictly ascending maturities, each valued on the index curve; solved
    tenor by tenor."""
def premium_contract(instrument: Instrument) -> Instrument:
    """The credit default swap a tranche, an nth-to-default basket, an index CDS
    or a credit-linked note pays its premium on, as an instrument of its own:
    its premium leg is the product's premium schedule, its entity the curve
    the product references, and it books and prices like any CDS."""
class NoteComponents:
    """What a credit-linked note's investor holds, part by part. The note's
    value is their sum, signed by side."""

    @property
    def coupons(self) -> float:
        """The survival-weighted coupons."""
    @property
    def redemption(self) -> float:
        """The survival-weighted par redemption."""
    @property
    def recovery(self) -> float:
        """The recovery of face on default."""

def note_components(instrument: Instrument, market: MarketContext) -> NoteComponents:
    """A credit-linked note's coupons, redemption and recovery, each read by
    its name."""
def index_ratio(instrument: Instrument, market: MarketContext, date: datetime.date | str) -> float:
    """The linker's index ratio at `date`: the lagged index level over the base."""
def street_index_ratio(
    instrument: Instrument, market: MarketContext, linker_convention: LinkerConvention | str, date: datetime.date | str
) -> float:
    """The linker's **street** index ratio, by its market's convention.

    Distinct from `index_ratio`, which is the observation the bond's *value* is
    built from. This is the rule its *quote* is expressed in: most markets
    interpolate daily inside the lagged month, then round by their own chain.

    `linker_convention` is one of `tips`/`us_tips`, `rrb`/`canadian_rrb`,
    `gilt`/`uk_dmo`, `anbima`/`ntnb`, `aofm`/`australian`.
    """

def linker_real_price_from_real_yield(
    instrument: Instrument,
    linker_convention: LinkerConvention | str,
    real_yield: float,
    settlement: datetime.date | str,
    price_basis: PriceBasis | str = "clean",
) -> float:
    """The real dirty or clean price at a street real yield — TIPS, Canadian RRBs
    and UK gilts at the three-month lag.
    """
def linker_real_yield_from_real_price(
    instrument: Instrument, linker_convention: str, real_clean: float, settlement: datetime.date | str
) -> float:
    """The street real yield implied by a real **clean** quote."""
def uk_money_yield_from_real_yield(real_yield: float, assumed_inflation: float | None = None) -> float:
    """The DMO money yield a real yield implies. Defaults to the DMO's 3%."""

def uk_money_dirty_price_from_real_yield(
    instrument: Instrument,
    market: MarketContext,
    real_yield: float,
    settlement: datetime.date | str,
    assumed_inflation: float | None = None,
) -> float:
    """The UK **money** dirty price at a semiannual real yield."""
def anbima_nominal_value(instrument: Instrument, market: MarketContext, date: datetime.date | str) -> float:
    """The ANBIMA VNA at `date`."""
def australian_indexation_factor(instrument: Instrument, market: MarketContext, date: datetime.date | str) -> float:
    """The Australian `Kt` indexation factor at `date`, in ratio form."""
def reference_index(
    instrument: Instrument, market: MarketContext, observation: MonthObservation | str, date: datetime.date | str
) -> float:
    """The linker's **street** reference index at `date`.

    `observation` is `"flat"` (one published figure for the lagged month) or
    `"daily"` (interpolated between the lagged month and the next by the
    day-of-month fraction). This is what a *quote* reads; `index_ratio` is what
    the bond's *value* is built from.
    """

def uk_money_accrued(
    instrument: Instrument,
    market: MarketContext,
    settlement: datetime.date | str,
    assumed_inflation: float | None = None,
) -> float:
    """The UK **money** accrued per 100 at `settlement`. Defaults to the DMO's 3%."""

def uk_real_yield_from_money_yield(money_yield: float, assumed_inflation: float | None = None) -> float:
    """The real yield a DMO money yield implies — the inverse of `uk_money_yield_from_real_yield`."""

def uk_real_yield_from_money_dirty_price(
    instrument: Instrument,
    market: MarketContext,
    money_dirty: float,
    settlement: datetime.date | str,
    assumed_inflation: float | None = None,
) -> float:
    """The real yield implied by a UK **money** dirty price — the inverse of `uk_money_dirty_price_from_real_yield`."""

class AnbimaQuote:
    """An ANBIMA quotation: its parcels, the *cotação* and the unit price."""

    @property
    def cotacao(self) -> float:
        """The quotation per cent of VNA, truncated to four decimals."""
    @property
    def unit_price(self) -> float:
        """The unit price (PU) `VNA · cotação / 100`, truncated to six decimals."""
    @property
    def parcels(self) -> list[tuple[datetime.date, int, float]]:
        """`(date, du, pv)` per parcel in payment order."""

def anbima_price_from_real_yield(
    instrument: Instrument,
    market: MarketContext,
    real_yield: float,
    settlement: datetime.date | str,
    calendar: Calendar,
    vna: float | None = None,
) -> AnbimaQuote:
    """The ANBIMA quotation at a real yield `real_yield`, on BUS/252 over `calendar`.

    `vna` is the published face value; omitted, the curve-based VNA at
    `settlement` stands in.
    """

def anbima_real_yield_from_price(
    instrument: Instrument,
    market: MarketContext,
    price: float,
    settlement: datetime.date | str,
    calendar: Calendar,
    vna: float | None = None,
) -> float:
    """The real yield implied by an ANBIMA unit price. The price is a step
    function of the yield, so the solve lands on the step containing the quote."""

def australian_coupon_factor(
    instrument: Instrument, market: MarketContext, next_coupon: datetime.date | str
) -> float:
    """The AOFM `p` for the payment at `next_coupon`, rounded to two places."""

def australian_price_from_real_yield(
    instrument: Instrument,
    market: MarketContext,
    real_yield: float,
    settlement: datetime.date | str,
    kt: float | None = None,
) -> float:
    """The AOFM price per 100 face at a quarterly real yield. `kt` is the
    published factor; omitted, the curve-based `Kt` at `settlement` stands in."""

def australian_real_yield_from_price(
    instrument: Instrument,
    market: MarketContext,
    price: float,
    settlement: datetime.date | str,
    kt: float | None = None,
) -> float:
    """The quarterly real yield implied by an AOFM price, on the step
    containing the quote."""
class LinkerInvoice:
    """An inflation-linked bond's settlement invoice per 100 of face."""

    @property
    def index_ratio(self) -> float:
        """The index ratio the real amounts are scaled by."""
    @property
    def clean(self) -> float:
        """The clean price in money terms."""
    @property
    def accrued(self) -> float:
        """The accrued interest in money terms."""
    @property
    def dirty(self) -> float:
        """`clean + accrued`: what settles."""

def linker_invoice(
    instrument: Instrument,
    market: MarketContext,
    linker_convention: LinkerConvention | str,
    real_clean: float,
    settlement: datetime.date | str,
) -> LinkerInvoice:
    """The settlement invoice per 100 nominal: its index ratio, clean price,
    accrued and dirty price, each read by its name."""
def forward_price(
    bond: FixedRateBond,
    market: MarketContext,
    forward_date: datetime.date | str,
    price_basis: PriceBasis | str = "clean",
    repo_key: str | None = None,
    *,
    coupon_discounting: CouponDiscounting | str = "repo",
) -> float:
    """The bond's forward price per 100 at `forward_date`, carried on the repo
    curve under `repo_key` or on the discount curve itself.
    Use ``CouponDiscounting.Csa`` or ``"csa"`` to subtract the CSA present value of
    coupons paid through delivery. The default is ``CouponDiscounting.Repo`` or ``"repo"``.

    ``price_basis`` is ``clean`` or ``dirty``; the two differ by the accrued interest
    at the forward date, which carries no curve risk.
    """

def bond_future_analysis(
    future: BondFuture, market: MarketContext, futures_price: float
) -> BondFutureAnalysis:
    """The basket of `future` on `market`, at a quoted `futures_price` per 100."""
def black76(forward: float, strike: float, vol: float, expiry_years: float, kind: OptionKind | str) -> float:
    """The Black-76 forward-lognormal price, undiscounted: `kind` is `call` or
    `put`. A forward that isn't positive, or a negative strike, is refused; a
    zero strike prices the call at the forward and the put at zero.

    `vol` is the annualized lognormal volatility as a decimal and `expiry_years` is
    the time to expiry in years. The price is in the forward's units.
    """
def bachelier(forward: float, strike: float, vol: float, expiry_years: float, kind: OptionKind | str) -> float:
    """The Bachelier (normal) forward price, undiscounted; defined for negative
    forwards and strikes.

    `vol` is the annualized normal volatility in the forward's units (0.01 is
    100 basis points on a decimal rate) and `expiry_years` is the time to expiry in
    years. The price is in the forward's units.
    """
def black76_implied_vol(
    price: float, forward: float, strike: float, expiry_years: float, kind: OptionKind | str
) -> float | None:
    """The Black-76 volatility implying `price`, or `None` where no volatility
    does — a reading off a price, not a valuation.
    """
def norm_cdf(x: float) -> float:
    """The standard normal cumulative distribution."""
def inv_norm_cdf(p: float) -> float:
    """The inverse of the standard normal cumulative distribution."""
def expected_tranche_loss(
    pd: float,
    lgd: float,
    attach: float,
    detach: float,
    rho: float,
    *,
    factor_dof: float | None = None,
    idiosyncratic_dof: float | None = None,
) -> float:
    """The large-pool expected tranche loss as a pool-loss fraction under the
    one-factor Gaussian copula, or the double-t with `factor_dof` and
    `idiosyncratic_dof` (both or neither). Bounds outside
    `0 <= attach < detach <= 1`, a correlation outside `[0, 1)` or a dof not
    above 2 raise `ValueError`."""

def basket_survival_probability(
    pds: list[float],
    rho: float,
    n: int,
    *,
    factor_dof: float | None = None,
    idiosyncratic_dof: float | None = None,
) -> float:
    """`P(fewer than n defaults)` for a finite basket under the one-factor
    Gaussian copula, or the double-t with `factor_dof` and
    `idiosyncratic_dof` (both or neither), from each name's own default
    probability."""

def payer_swaption(
    mean_reversion: float,
    sigma: float,
    curve: DiscountCurve,
    expiry: datetime.date | str,
    pay_dates: list[datetime.date | str],
    accruals: list[float],
    fixed_rate: float,
) -> float:
    """A European payer swaption under Hull-White, per unit notional: the
    par-struck put on the coupon bond paying `fixed_rate × accrual` on
    `pay_dates` plus redemption, on `curve`.
    """
def receiver_swaption(
    mean_reversion: float,
    sigma: float,
    curve: DiscountCurve,
    expiry: datetime.date | str,
    pay_dates: list[datetime.date | str],
    accruals: list[float],
    fixed_rate: float,
) -> float:
    """A European receiver swaption under Hull-White, per unit notional: the
    par-struck call on the same coupon bond as `payer_swaption`.
    """
class HullWhite:
    """A validated one-factor Hull-White model: mean reversion `a` (strictly
    positive) and a volatility — a non-negative float, or `(t_end, σ)` pieces
    with strictly increasing positive ends in years, the last extending flat."""

    def __init__(
        self, mean_reversion: float, sigma: float | list[tuple[float, float]]
    ) -> None: ...
    @property
    def mean_reversion(self) -> float:
        """Mean-reversion speed `a`."""
    @property
    def sigma(self) -> float | list[tuple[float, float]]:
        """Short-rate volatility: the float for a flat model, the pieces otherwise."""
    def variance(self, s: float, t: float) -> float:
        """`V(s, t)`: the variance of the Gaussian factor at `t` given its state at `s`."""
    def drift_convexity(self, t: float) -> float:
        """`C(t)`: the drift convexity `Cov(∫₀ᵗ x, x_t)`."""
    def integrated_variance(self, s: float, t: float) -> float:
        """`I(s, t)`: the variance of `∫ₛᵗ x` given the state at `s`."""
    def convexity_exponent(self, t: float, maturity: float) -> float:
        """`Λ`: the futures convexity exponent of a term rate fixing at `t` and
        running to `maturity` (years), `E[1/P(t, T)] = P(0, t)/P(0, T)·e^Λ`."""
    def compounded_convexity_exponent(self, start: float, end: float) -> float:
        """The compounded futures convexity exponent from `start` to `end`
        (years): what `with_hull_white_convexity` applies to a futures rate
        compounded in arrears."""
    def b(self, t: float, maturity: float) -> float:
        """`B(t, T) = (1 − e^{−a(T−t)}) / a`, in years."""
    def bond_option_vol(self, expiry_years: float, bond_maturity: float) -> float:
        """The volatility of the `bond_maturity` discount bond seen from `expiry_years`, in years."""

class Gaussian2:
    """G2++ with constant mean reversions, annual volatilities and correlation."""
    def __init__(self, a: float, b: float, sigma: float, eta: float, rho: float) -> None: ...
    def bermudan_lsm(self, market: MarketContext, instrument: Instrument, *, paths: int = 32768, seed: int = 42) -> tuple[float, float]:
        """Return out-of-sample value and standard error under G2++."""
    def ratchet_swap(self, curve: DiscountCurve, dates: list[datetime.date | str], periods: list[tuple[float, float, float, float | None]], limits: tuple[float, float, float], *, callable_by: CallableBy | str = "holder", paths: int = 32768, seed: int = 42) -> tuple[float, float]:
        """Receive ratcheted resets and pay fixed. Give year fraction, notional, fixed rate and optional termination settlement per period. Limits are previous rate, rise and fall."""

def least_squares_mc(rows: list[list[tuple[list[float], float | None, float]]]) -> tuple[float, float]:
    """Rows by date and path of three state coordinates, optional exercise and cash if continued, in discounted units."""
def risk_coordinates(market: MarketContext) -> list[str]:
    """Stored parameter labels in directional risk order."""
def bermudan_cross_risk(market: MarketContext, instrument: Instrument, x: list[float], y: list[float]) -> list[float]:
    """NPV, dx, dy, dxx, dyy, dxy for two stored-input directions."""
def bermudan_convergence(market: MarketContext, instrument: Instrument, steps: list[int]) -> list[tuple[int, float, list[tuple[datetime.date, list[tuple[float, float]]]]]]:
    """Return steps, value and short-rate exercise intervals for each resolution."""
def scheduled_callable_swap(option: Instrument, *, callable_by: CallableBy | str = "holder") -> Instrument:
    """Convert a nonstandard swaption into a cancellable scheduled swap. Rebates are signed to its holder."""

class BermudanPortfolio:
    """A reusable shared tree for one market snapshot."""

    def __init__(self, market: MarketContext, options: list[Instrument], steps: int | None = None) -> None: ...
    @property
    def n_steps(self) -> int:
        """Number of intervals on the shared tree."""
    def prices(self) -> list[float]:
        """Return values in portfolio order on the shared tree."""
    def npv(self, index: int) -> float:
        """Return one value by zero-based portfolio index."""
    def exercise_regions(self, index: int) -> list[tuple[datetime.date, list[tuple[float, float]]]]:
        """Return each exercise date and its inclusive short-rate intervals on the market curve. Ties continue."""

def bermudan_gaussian(market: MarketContext, instrument: Instrument, half_grid: int = 256) -> float:
    """Integrate a Bermudan over eight Gaussian standard deviations on either side of the mean."""
def bermudan_quote_risk(market: MarketContext, instrument: Instrument, fit: HullWhiteFit) -> tuple[float, list[tuple[datetime.date, datetime.date, float]]]:
    """Return price and (expiry, end, sensitivity) rows per unit normal volatility for explicit quotes."""
def ratchet_rates(previous: float, max_up: float, max_down: float, rates: list[float]) -> list[float]:
    """Clamp each all-in reset relative to the previous paid rate along a single path."""

class HullWhiteLattice:
    """The Hull-White trinomial lattice, built and curve-fitted on construction."""

    def __init__(
        self,
        model: HullWhite,
        curve: DiscountCurve,
        horizon: datetime.date | str,
        steps_per_year: int = 50,
        mandatory: list[datetime.date | str] | None = None,
    ) -> None: ...
    def n_steps(self) -> int:
        """The number of steps; there are `n_steps + 1` slices."""
    def dates(self) -> list[datetime.date]:
        """The slice dates, the reference date first."""
    def times(self) -> list[float]:
        """The slice times in years from the reference date."""
    def step_of(self, date: datetime.date | str) -> int | None:
        """Exact on a grid date, else the nearest slice, or `None` outside the grid."""
    def levels(self, step: int) -> list[int]:
        """The node levels `j` at `step`, from `−half_width` to `half_width`."""
    def node_rate(self, step: int, level: int) -> float:
        """The short rate at node `(step, level)`."""
    def discount_bond(self, maturity: datetime.date | str, oas: float = 0.0) -> float:
        """A unit payment at `maturity` rolled back to the root under a continuous spread."""

def discount_bond_affine(
    model: HullWhite, curve: DiscountCurve, t: datetime.date | str, maturity: datetime.date | str
) -> tuple[float, float]:
    """`(A, B)` with `P(t, maturity; r) = A · exp(−B · r)`."""

def sigma_from_price(
    model: HullWhite,
    curve: DiscountCurve,
    expiry: datetime.date | str,
    bond_maturity: datetime.date | str,
    strike: float,
    kind: OptionKind | str,
    target_price: float,
) -> tuple[float, float, float] | None:
    """The Hull-White σ at which the zero-bond option prices at `target_price`,
    as `(sigma, d_sigma_d_price, price)` — the implicit-function derivative of
    the fit beside it — or `None` where no σ reaches the price. `model`'s mean
    reversion is held; its σ is ignored."""

def zero_bond_option(
    model: HullWhite,
    curve: DiscountCurve,
    expiry: datetime.date | str,
    bond_maturity: datetime.date | str,
    strike: float,
    kind: OptionKind | str,
) -> float:
    """The closed-form option on a discount bond, per unit face; `kind` is `call` or `put`."""

def coupon_bond_option(
    model: HullWhite,
    curve: DiscountCurve,
    expiry: datetime.date | str,
    pay_dates: list[datetime.date | str],
    coupons: list[float],
    strike: float,
    kind: OptionKind | str,
) -> float:
    """Jamshidian's decomposition, per unit face; `coupons` include the redemption."""

def instantaneous_forward(curve: DiscountCurve, date: datetime.date | str) -> float:
    """`f(0, date)` off the curve by the lattice fit's own week-wide stencil."""

def compounded_oas(oas: float, frequency: Frequency | str) -> float:
    """A continuous spread quoted at a periodic frequency: `m · (exp(s/m) − 1)`."""

def fx_delta(
    forward: float,
    strike: float,
    vol: float,
    expiry_years: float,
    df_base: float,
    delta_convention: DeltaConvention | str,
    kind: OptionKind | str,
) -> float:
    """The Garman–Kohlhagen delta of a `kind` option at `strike`, under
    `delta_convention` — the core's `delta`, named for its market here.
    """
def strike_from_delta(
    target: float, forward: float, vol: float, expiry_years: float, df_base: float, delta_convention: DeltaConvention | str
) -> float:
    """The strike whose signed delta is `target` under `delta_convention` — calls
    positive, puts negative.
    """
def atm_delta_neutral_strike(
    forward: float, vol: float, expiry_years: float, delta_convention: DeltaConvention | str
) -> float:
    """The delta-neutral at-the-money strike under `delta_convention`."""
def strip_from_callable(
    instrument: Instrument, valuation: datetime.date | str
) -> list[tuple[datetime.date, datetime.date]]:
    """The co-terminal swaption strip a callable implies: one `(expiry, end)`
    per exercisable call, each running to the bond's maturity.
    """
def calibrate_hull_white(
    market: MarketContext,
    instrument: Instrument,
    mean_reversion: float,
    shape: SigmaShape | str = "flat",
) -> HullWhiteFit:
    """Fits Hull–White's volatility to the ATM normal vols `market` quotes on
    the strip `instrument` implies, holding `mean_reversion` fixed — flat by
    least squares, or `shape="piecewise"` for one piece per strip expiry.
    """
def calibrate_hull_white_joint(
    market: MarketContext,
    currency: str,
    strip: list[tuple[datetime.date | str, datetime.date | str]],
    *,
    collateral: str | None = None,
) -> HullWhiteFit:
    """Fit flat sigma and mean reversion together from independent ATM quotes."""
def calibrate_hull_white_to_strip(
    market: MarketContext,
    currency: str,
    strip: list[tuple[datetime.date | str, datetime.date | str]],
    mean_reversion: float,
    *,
    collateral: str | None = None,
    shape: SigmaShape | str = "flat",
) -> HullWhiteFit:
    """Fits Hull–White's volatility to the ATM normal vols `market` quotes on
    an explicit strip of `(expiry, end)` pairs — each the flat vol pinned under
    the point's label, else the at-the-money vol of the currency's normal
    swaption surface — holding `mean_reversion`
    fixed — the input `calibration.hull_white` derives from a callable,
    supplied directly. `collateral` names the discounting currency;
    `currency`'s own when `None`. `shape` as for `calibrate_hull_white`.
    """
def calibrate_hull_white_and_pin(
    market: MarketContext,
    instrument: Instrument,
    mean_reversion: float,
    shape: SigmaShape | str = "flat",
) -> tuple[MarketContext, HullWhiteFit]:
    """The fit, and the market with its σ and mean reversion pinned — ready to
    price the callable it was fitted to.
    """
def explain_intraday_pnl(
    positions: list[PositionActivity],
    start: datetime.datetime,
    end: datetime.datetime,
    *,
    max_mark_age: datetime.timedelta,
) -> IntradayPnl:
    """Explains the P&L of `positions` from `start`, included, to `end`,
    excluded: closing value less opening value plus net cash from fills, fees,
    funding and option settlements.

    A mark may be up to `max_mark_age` old at the time it is used and may not
    come after it, and so may an option market. A position that ends flat needs no closing mark. A transfer
    adds no P&L when it happens.

    Raises `ValueError` for an invalid input, for sizes that do not reconcile
    and for marks that cannot be used, naming each. Times need a time zone.
    """
def reset_pnl(book: Book, start: MarketContext, end: MarketContext) -> ResetPnl:
    """The reset P&L of `book` from `start` to `end`: one row per print `end`
    holds and `start` does not, or holds at another value, each the exact
    revaluation from the forecast it replaced to the print, beside the move and
    the book's sensitivity to it.

    Raises `ValueError` where the two markets are valued on different days, or
    differ by anything other than the prints.

    The reading between two **markets** the caller holds, with no IO.
    ``Book.reset_pnl(start, end)`` reads the same step off the market the
    book carries, fetching the later print itself.
    """
def predicted_pnl(book: Book, start: MarketContext, end: MarketContext) -> PredictedPnl:
    """The predicted explain of `book` between two markets of the same shape, a
    print the `end` market alone holds being the reset step rather than a
    difference of shape.

    Raises `ValueError` where `end` differs from `start` by more than its
    parameters — a market under a scenario, whose shock the risk vector has no
    coordinate for; `explain_pnl` attributes such a move.

    The reading between two **markets** the caller holds, with no IO.
    ``Book.predicted_pnl(start, end)`` reads it off the market the book
    carries, fetching what it lacks.
    """
def explain_pnl(
    book: Book, start: MarketContext, end: MarketContext, order: list[Axis | str] | None = None
) -> ExplainReport:
    """The step-revaluation explain of `book` between two markets: the prints
    `end` holds that `start` does not are published first, as the `resets`
    leg, then the axes move in `order` (the core's default order when `None`).

    Each step takes the axis's curves as `end` holds them — a scenario's
    shock included — and its parameters at `end`'s values, so a market under
    a scenario is explained on the axes the scenario moved, and the last step
    is `book.npv(after)` exactly.

    The reading between two **markets** the caller holds, with no IO and
    nothing but the markets' difference explained. ``Book.explain_pnl(start,
    end)`` reads between two **dates** of the market the book carries: it
    fetches what either lacks and, across days, opens with `cash` and `carry`.
    """
def reconcile(predicted: PredictedPnl, explained: ExplainReport) -> Reconciliation:
    """The two explains aligned by axis."""
def default_order() -> list[str]:
    """The axis order `explain_pnl` uses when given none."""
def delta(
    axis: Axis | str,
    basis: Basis | str = "zero",
    aggregation: Aggregation | str = "total",
    scale: Scale | str | None = None,
) -> Measure:
    """The typed spelling of ``delta:<axis>[:<basis>[:<aggregation>]][:<scale>]``:
    a first-order sensitivity on ``axis``, against ``basis``, collapsed by
    ``aggregation``, in ``scale`` where one is stated. Each part takes its
    class or its string."""

class Calendar:
    """A business-day calendar, resolved from a lookup expression.

    The expression is a business-centre code (``"GBLO"``) or a comma-separated
    list joined into the union of its members' holidays (``"GBLO,EUTA"``).
    ``"EVERYDAY"`` names the calendar on which every day is a business day and
    ``"WEEKDAYS"`` the one on which only weekends are not. A value date that
    must also be good on a second calendar is stated with ``Calendar.settle``'s
    ``settlement``.

    Calendars are immutable. No operation amends the calendar in hand: there is
    no ``add_holiday``, no ``remove_holiday``, and nothing here changes what any
    other holder resolves for a centre.

    Construction is a different thing from amendment, and is permitted:
    ``from_holidays`` builds a calendar from an explicit holiday set, and
    ``amended`` derives one from a calendar in hand. Both return a new value,
    register nothing, and leave every other holder's resolution unchanged.
    """

    def __init__(self, expression: str) -> None: ...
    @staticmethod
    def from_holidays(
        name: str,
        holidays: list[datetime.date | str],
        weekend: list[DayOfWeek | str] | None = None,
    ) -> Calendar:
        """Builds a calendar from an explicit holiday set, for a market the shipped
        registry does not carry.

        **Registers nothing and mutates nothing.** The result is a value the
        caller passes explicitly; every registry calendar resolves afterwards to
        exactly what it resolved to before, and no other holder can observe that
        this was built. That is the distinction the calendar layer actually
        draws: shared mutable state is refused, construction is not.

        `weekend` names the days that are not business days, parsed by the core's
        own day-of-week vocabulary; it defaults to Saturday and Sunday.

        A registered business centre's name is **refused**. Two calendars
        claiming the same centre and disagreeing about its holidays is the
        failure the registry exists to prevent, and building one under a name the
        lookup already answers would reintroduce it.
        """
    def amended(
        self,
        closing: list[datetime.date | str] | None = None,
        opening: list[datetime.date | str] | None = None,
    ) -> Calendar:
        """Derives a **new** calendar from this one, closing `closing` and opening
        `opening`.

        This is how a caller says "GBLO, plus the closure announced after the
        shipped table was generated" without enumerating a century of UK bank
        holidays. `from_holidays` takes a whole holiday set; this takes a
        difference from a calendar already in hand.

        **The receiver is unchanged.** Nothing is registered, nothing is
        amended in place, and every other holder — including a later
        `Calendar("GBLO")` — resolves exactly what it resolved before. The
        result is a value you pass explicitly.

        The derived calendar takes a name of its own that `Calendar(...)` does
        not resolve, so it can never be a second calendar claiming a registered
        centre.

        Both sets are taken in **one call**. Each derivation rebuilds the
        calendar's grid, so deriving three times to close three dates pays that
        cost three times; and taking both together makes the result independent
        of the order they are supplied in. A date named in both is refused.

        This rebuilds the calendar — it belongs in setup, not on a pricing path.
        """
    @staticmethod
    def join(calendars: list[Calendar], rule: JointCalendarRule | str = "join_holidays") -> Calendar:
        """`calendars` combined under `rule`: `JoinHolidays` (a holiday in any
        member is a holiday — what a comma in an expression means) or
        `JoinBusinessDays` (a business day in any member is a business day)."""
    def expression(self) -> str:
        """The expression this calendar was resolved from."""
    def name(self) -> str:
        """The resolved calendar's own name (diagnostic)."""
    def is_weekend(self, date: datetime.date | str) -> bool:
        """Whether `date` falls on the weekend of this calendar's week."""
    def is_holiday(self, date: datetime.date | str) -> bool:
        """Whether ``date`` is closed for a reason beyond the weekend.

        A listed closure, not a Saturday: a weekend day carrying no listed
        closure is not a holiday, so ``is_weekend`` and ``is_holiday`` do not
        overlap. Selects exactly the dates ``holidays`` returns.
        """

    def is_business_day(self, date: datetime.date | str) -> bool:
        """Whether `date` is a good business day."""
    def adjust(
        self, date: datetime.date | str, business_day_convention: BusinessDayConvention | str
    ) -> datetime.date:
        """Rolls `date` to a business day under `business_day_convention`."""
    def settle(
        self,
        date: datetime.date | str,
        n: int,
        day_type: DayType | str = "business",
        settlement: Calendar | None = None,
        business_day_convention: BusinessDayConvention | str = "FOLLOWING",
    ) -> datetime.date:
        """Advance `date` by a lag of `n` `business` days on this calendar (or
        `calendar` days, settled afterwards; `day_type` says which) and roll the result under
        `business_day_convention`: onto a business day of this calendar, or,
        when `settlement` is given, onto a day that is a business day of both —
        the way a value date is stated over two calendars."""
    def advance(
        self,
        date: datetime.date | str,
        tenor: Period | str,
        business_day_convention: BusinessDayConvention | str = "MODFOLLOWING",
        end_of_month: bool = False,
        *,
        roll_convention: RollConvention | str | None = None,
    ) -> datetime.date:
        """`date` plus `tenor`, adjusted by the convention.

        `"4B"` (either case) is four good business days on this calendar, the
        same date as `add_business_days(date, 4)`; `"4D"` stays calendar days.

        With `end_of_month` set, a month or year tenor from a date on or after
        its month's last business day lands on the last *business* day of the
        target month whatever the convention — the money-market end/end rule a
        deposit or index window follows. This is not the schedule roll:
        `dates.schedule(.., end_of_month=True)` puts a boundary on the calendar
        month end and then adjusts it, so the two differ under `"Following"`
        or `"None"` on a weekend month end.

        `roll_convention` snaps the advanced date before it is adjusted: a day of the
        month from 1 to 30 (`"15"`), `"EOM"` for the month end, or one of the
        named conventions.
        `end_of_month` supersedes it, as it does in a schedule."""
    def last_business_day_of_month(self, date: datetime.date | str) -> datetime.date:
        """The last **business** day of `date`'s month. The calendar month end is
        the free function `last_day_of_month`, which is blind to holidays.
        """
    def is_end_of_month(self, date: datetime.date | str) -> bool:
        """Whether `date` is its month's last business day. Strict: a trailing
        weekend day is not, though it does anchor the end-of-month roll.
        """
    def is_month_end_anchor(self, date: datetime.date | str) -> bool:
        """Whether `date` anchors the end-of-month roll — on or after its month's
        last business day, so a month-end falling on a Saturday still fires.
        """
    def next_business_day(self, date: datetime.date | str) -> datetime.date:
        """The first business day on or after `date`."""
    def previous_business_day(self, date: datetime.date | str) -> datetime.date:
        """The first business day on or before `date`."""
    def add_business_days(self, date: datetime.date | str, n: int) -> datetime.date:
        """Steps `date` by `n` good business days. Negative looks backward; zero
        returns `date` unchanged even where it is itself a holiday. This is the
        primitive a settlement or fixing lag is built on.
        """
    def business_days_between(
        self,
        start: datetime.date | str,
        end: datetime.date | str,
        *,
        include_first: bool | None = None,
        include_last: bool | None = None,
    ) -> int:
        """The number of business days in the half-open interval `[start, end)`,
        zero when `start` is not before `end`: what `BUS/252` divides. With
        `include_first` or `include_last` stated, each endpoint's inclusion is
        as stated (the other taking its half-open default), and reversing the
        dates negates the count with the flags swapped.
        """
    def holidays(
        self, start: datetime.date | str, end: datetime.date | str, include_weekends: bool = False
    ) -> list[datetime.date]:
        """The non-business days in the inclusive range, ascending. Weekends are
        included only when asked for. Both endpoints are required: a calendar
        spans a century and an unbounded listing is not a useful answer.
        """
    def business_days(
        self, start: datetime.date | str, end: datetime.date | str
    ) -> list[datetime.date]:
        """The business days in the inclusive range, ascending."""

class DayCountFraction:
    """A day-count convention, named once and measured with repeatedly.

    Every convention is a named member — ``DayCountFraction.ActActIcma`` is
    ``DayCountFraction("ACT/ACT.ICMA")`` — and every parameter that takes a
    day count takes the member or its code. ``repr`` is the member's address;
    ``str`` and ``code()`` are the code."""

    Act360: DayCountFraction
    Act365Fixed: DayCountFraction
    Nl365: DayCountFraction
    Thirty360: DayCountFraction
    Thirty360Us: DayCountFraction
    ThirtyE360: DayCountFraction
    ThirtyE360Isda: DayCountFraction
    ActActIsda: DayCountFraction
    ActActIcma: DayCountFraction
    ActActAfb: DayCountFraction
    Bus252: DayCountFraction
    OnePerPeriod: DayCountFraction
    Act364: DayCountFraction
    Act36525: DayCountFraction
    Act366: DayCountFraction
    Act360Inclusive: DayCountFraction
    Act36525Inclusive: DayCountFraction
    Act366Inclusive: DayCountFraction
    Thirty360Italian: DayCountFraction
    Thirty365: DayCountFraction
    Simple: DayCountFraction
    OneInclusive: DayCountFraction

    def __init__(self, code: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The convention's canonical code."""
    @staticmethod
    def members() -> list["DayCountFraction"]:
        """Every named member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "DayCountFraction":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""
    def days_between(self, start: datetime.date | str, end: datetime.date | str) -> int:
        """Signed day count before annualization."""
    def days_between_with_context(
        self,
        start: datetime.date | str,
        end: datetime.date | str,
        period_end: datetime.date | str,
        frequency: Frequency | str,
        schedule_end: datetime.date | str,
        end_of_month: bool = False,
        reference_days: int | None = None,
    ) -> int:
        """Signed day count before annualization."""
    def days_between_with_calendar(
        self, start: datetime.date | str, end: datetime.date | str, calendar: Calendar
    ) -> int:
        """Signed day count before annualization."""
    @staticmethod
    def canadian_year_fraction(
        start: datetime.date | str,
        end: datetime.date | str,
        reference_start: datetime.date | str | None = None,
        reference_end: datetime.date | str | None = None,
    ) -> float:
        """ACT/365.CANADIAN requires explicit coupon reference dates for nonzero spans."""
    @staticmethod
    def canadian_accruals(
        dates: list[datetime.date | str],
        reference_starts: list[datetime.date | str],
        reference_ends: list[datetime.date | str],
    ) -> list[float]:
        """Canadian fractions for adjacent coupon dates and one reference pair per coupon."""
    def year_fraction_to_date(
        self,
        start: datetime.date | str,
        target: float,
        *,
        calendar: Calendar | None = None,
        period_end: datetime.date | str | None = None,
        frequency: Frequency | str | None = None,
        schedule_end: datetime.date | str | None = None,
        end_of_month: bool = False,
        reference_days: int | None = None,
    ) -> datetime.date:
        """Nearest date. A corrected exact hit wins on a plateau, otherwise ties follow the search."""
    def year_fraction(self, start: datetime.date | str, end: datetime.date | str) -> float:
        """The year fraction between two dates. ISDA and AFB negate reversed intervals.

        A convention that wants period context or a business calendar —
        `ACT/ACT.ICMA`, `30E/360.ISDA`, `30U/360`, `BUS/252` — is answered under
        its context-free reading here: `ACT/ACT.ICMA` measures the two dates as
        their own reference period, and `30U/360` applies no end-of-month February
        rule. The two methods below give each what it wants.
        """
    def year_fraction_with_context(
        self,
        start: datetime.date | str,
        end: datetime.date | str,
        period_end: datetime.date | str,
        frequency: Frequency | str,
        schedule_end: datetime.date | str,
        end_of_month: bool = False,
        reference_days: int | None = None,
    ) -> float:
        """The year fraction with the schedule context the period-aware
        conventions read: the containing period's end, the coupon frequency,
        the schedule's maturity, and whether it rolls on month end.

        `reference_days` states an explicit ICMA reference-period length for the
        markets whose coupons chain in exact day steps (91/182/364); omitting it
        recovers the reference period by stepping back one frequency tenor,
        which is what a calendar-month market wants.
        """
    def year_fraction_with_calendar(
        self, start: datetime.date | str, end: datetime.date | str, calendar: Calendar
    ) -> float:
        """The year fraction measured against a business calendar — what `BUS/252`
        divides its business-day count by. Conventions that ignore the calendar
        return what they would have returned without one.
        """

class BusinessDayConvention:
    """How a non-business date rolls to a business date.

    A member is a spelling of the core value the string names — its ``code()``
    is the string the parser takes — so every parameter that takes a
    business-day convention takes the member or the string. The core's ``None``
    (no adjustment) is the member ``Unadjusted``, because ``X.None`` cannot be
    written in Python; the strings ``"None"`` and ``"NONE"`` still parse to it.
    A member is not equal to its string."""

    Following: BusinessDayConvention
    ModifiedFollowing: BusinessDayConvention
    Preceding: BusinessDayConvention
    ModifiedPreceding: BusinessDayConvention
    Unadjusted: BusinessDayConvention
    Nearest: BusinessDayConvention
    HalfMonthModifiedFollowing: BusinessDayConvention

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["BusinessDayConvention"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "BusinessDayConvention":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class DateGenerationRule:
    """The direction a schedule is generated in: ``Backward`` from the
    termination (any stub at the front), ``Forward`` from the effective date
    (the stub at the back), or ``Cds`` on the IMM roll dates. Every parameter
    that takes a date generation rule takes the member or the string."""

    Backward: DateGenerationRule
    Forward: DateGenerationRule
    Cds: DateGenerationRule

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["DateGenerationRule"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "DateGenerationRule":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class DayOfWeek:
    """A day of the week, as ``nth_weekday`` and ``next_weekday`` take it: the
    member or its name (``"Wednesday"``, ``"wed"``)."""

    Monday: DayOfWeek
    Tuesday: DayOfWeek
    Wednesday: DayOfWeek
    Thursday: DayOfWeek
    Friday: DayOfWeek
    Saturday: DayOfWeek
    Sunday: DayOfWeek

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["DayOfWeek"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "DayOfWeek":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class ImmCycle:
    """The IMM cycle a contract month belongs to: ``Quarterly`` (March, June,
    September, December) or ``Monthly``. Every IMM function takes the member
    or the string."""

    Quarterly: ImmCycle
    Monthly: ImmCycle

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["ImmCycle"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "ImmCycle":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class Side:
    """Which side of a swap draft the fixed leg is on: a ``Payer`` pays fixed, a
    ``Receiver`` receives it. ``ProductBuilder.with_side`` takes the member or
    the string."""

    Payer: Side
    Receiver: Side

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["Side"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "Side":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class TrsFunding:
    """Funding structure of a bond total return swap."""

    PartiallyFunded: TrsFunding
    FullyFunded: TrsFunding

    def __str__(self) -> str: ...
    def code(self) -> str:
        """Return the canonical spelling."""
    @staticmethod
    def members() -> list["TrsFunding"]:
        """List the supported funding structures."""
    @staticmethod
    def parse(spelling: str) -> "TrsFunding":
        """Parse a funding structure or raise ValueError."""

class TrsCouponTreatment:
    """How the swap delivers bond coupons."""

    Deferred: TrsCouponTreatment
    Paid: TrsCouponTreatment
    Reinvested: TrsCouponTreatment

    def __str__(self) -> str: ...
    def code(self) -> str:
        """Return the canonical spelling."""
    @staticmethod
    def members() -> list["TrsCouponTreatment"]:
        """Return the supported values."""
    @staticmethod
    def parse(spelling: str) -> "TrsCouponTreatment":
        """Return the member or raise ValueError."""

class ReinvestmentHorizon:
    """When reinvested coupons are paid."""

    NextReset: ReinvestmentHorizon
    Maturity: ReinvestmentHorizon

    def __str__(self) -> str: ...
    def code(self) -> str:
        """Return the canonical spelling."""
    @staticmethod
    def members() -> list["ReinvestmentHorizon"]:
        """Return the supported values."""
    @staticmethod
    def parse(spelling: str) -> "ReinvestmentHorizon":
        """Return the member or raise ValueError."""

class FundingValuation:
    """How the funding leg is valued."""

    Mtm: FundingValuation
    Accrual: FundingValuation

    def __str__(self) -> str: ...
    def code(self) -> str:
        """Return the canonical spelling."""
    @staticmethod
    def members() -> list["FundingValuation"]:
        """Return the supported values."""
    @staticmethod
    def parse(spelling: str) -> "FundingValuation":
        """Return the member or raise ValueError."""

class FundingDiscounting:
    """Discount curve for funding payments."""

    Csa: FundingDiscounting
    Repo: FundingDiscounting

    def __str__(self) -> str: ...
    def code(self) -> str:
        """Return the canonical spelling."""
    @staticmethod
    def members() -> list["FundingDiscounting"]:
        """Return the supported values."""
    @staticmethod
    def parse(spelling: str) -> "FundingDiscounting":
        """Return the member or raise ValueError."""

class RepoValuation:
    """Cash balance reported by a repo, before the optional security offset."""

    NetCash: RepoValuation
    OutstandingCash: RepoValuation
    Accrual: RepoValuation

    def __str__(self) -> str: ...
    def code(self) -> str:
        """Return net_cash, outstanding_cash or accrual."""
    @staticmethod
    def members() -> list["RepoValuation"]:
        """Return all supported valuation modes."""
    @staticmethod
    def parse(spelling: str) -> "RepoValuation":
        """Return the corresponding mode or raise ValueError."""

class RepoSide:
    """Which way a repo's cash goes: ``Repo`` borrows cash against the
    collateral, ``Reverse`` lends it. ``Template.repo`` and
    ``Template.tri_party_repo`` take the member or the string."""

    Repo: RepoSide
    Reverse: RepoSide

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["RepoSide"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "RepoSide":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class LoanSide:
    """Which way a securities loan's bond goes: the desk ``Lend``s it out or
    ``Borrow``s it in. ``Template.securities_loan`` takes the member or the
    string."""

    Lend: LoanSide
    Borrow: LoanSide

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["LoanSide"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "LoanSide":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class CallableBy:
    """Who may cancel a callable swap: the ``Holder`` (a right bought) or the
    ``Counterparty`` (a right sold). ``callable_swap`` takes the member or the
    string."""

    Holder: CallableBy
    Counterparty: CallableBy

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["CallableBy"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "CallableBy":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class MoneyMarketKind:
    """What a money-market trade is booked as: a ``Deposit`` or a ``Loan``. The
    kind changes no feature; a deposit's principal dated the valuation date is
    still to be placed, a loan's has been drawn. ``money_market`` takes the
    member or the string."""

    Deposit: MoneyMarketKind
    Loan: MoneyMarketKind

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["MoneyMarketKind"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "MoneyMarketKind":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class MoneyMarketDirection:
    """Which way a money-market trade's cash goes: the desk ``Lend``s it or
    ``Borrow``s it. ``money_market`` takes the member or the string."""

    Lend: MoneyMarketDirection
    Borrow: MoneyMarketDirection

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["MoneyMarketDirection"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "MoneyMarketDirection":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class Amortisation:
    """A money-market trade's amortisation profile: ``StraightLine`` repays
    equal principal each period, ``Annuity`` pays one level amount of interest
    and principal. ``money_market`` takes the member or the string."""

    StraightLine: Amortisation
    Annuity: Amortisation

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["Amortisation"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "Amortisation":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class CurveReading:
    """A curve's own reading pinned by ``curve_pin``: its ``DiscountFactor`` or
    its ``ZeroRate`` at a date, as the member or the string."""

    DiscountFactor: CurveReading
    ZeroRate: CurveReading

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["CurveReading"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "CurveReading":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class MeetingNode:
    """Where a meeting-OIS template nodes its calibration instruments: at the ``WindowEnd`` (where
    each decision's rate takes effect) or the swap's ``PaymentDate``.
    ``Template.with_meeting_node`` takes the member or the string."""

    WindowEnd: MeetingNode
    PaymentDate: MeetingNode

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["MeetingNode"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "MeetingNode":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class IndexInterpolation:
    """How an inflation index is read inside a month: the published ``Month``
    figure, or ``Interpolated`` by the day-of-month fraction. The inflation
    swaps and the linker take the member or the string."""

    Month: IndexInterpolation
    Interpolated: IndexInterpolation

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["IndexInterpolation"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "IndexInterpolation":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class InflationReceives:
    """Which leg an inflation swap's holder receives: the ``Inflation`` leg (the
    default) or the ``Fixed`` leg. The inflation swaps take the member or the
    string as ``receives=``."""

    Inflation: InflationReceives
    Fixed: InflationReceives

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["InflationReceives"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "InflationReceives":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class MonthObservation:
    """How a linker's street reference index observes the lagged month: ``Flat``
    (one published figure) or ``DailyInterpolated`` between it and the next.
    ``reference_index`` takes the member or the string."""

    Flat: MonthObservation
    DailyInterpolated: MonthObservation

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["MonthObservation"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "MonthObservation":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class LinkerConvention:
    """A linker market's street convention for its index ratio and real price:
    US TIPS, Canadian RRBs, UK gilts, ANBIMA NTN-Bs or Australian linkers. The
    street readers take the member or the string (``"tips"``, ``"gilt"``)."""

    UsTipsReal: LinkerConvention
    CanadianRrb: LinkerConvention
    UkDmo: LinkerConvention
    AnbimaBus252: LinkerConvention
    AustralianKt: LinkerConvention

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["LinkerConvention"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "LinkerConvention":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class FittedFormKind:
    """The parametric form a bond curve is fitted to. ``fit_bond_curve`` takes
    the member or the string (``"ns"``, ``"nss"``)."""

    NelsonSiegel: FittedFormKind
    Svensson: FittedFormKind
    ExponentialSplines: FittedFormKind
    CubicBSplines: FittedFormKind

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["FittedFormKind"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "FittedFormKind":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class FitWeights:
    """How a bond curve fit weights its quotes: by ``InverseDuration`` or
    ``Equal``. ``fit_bond_curve`` takes the member or the string."""

    InverseDuration: FitWeights
    Equal: FitWeights

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["FitWeights"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "FitWeights":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class Sensitivity:
    """A credit sensitivity ``Book.credit_bumps`` takes: each index's base
    ``Correlation``, each entity's market ``Recovery`` with its survival curve
    held, or ``RecoveryQuoteHeld`` with its CDS quotes held. The member or
    the string (``"recovery-quote-held"``)."""

    Correlation: Sensitivity
    Recovery: Sensitivity
    RecoveryQuoteHeld: Sensitivity

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["Sensitivity"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "Sensitivity":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class Frequency:
    """A coupon frequency: a named member, or a period a caller spells.

    ``Frequency("6M")`` is ``Frequency.SemiAnnual``; ``Frequency("28D")`` is
    the 28-day markets' coupon and has no named member. ``Once`` is a single
    payment at maturity with no recurring period, and is refused where a
    schedule is generated. Every parameter that takes a frequency takes the
    member or its spelling; a member is not equal to its string."""

    Annual: Frequency
    SemiAnnual: Frequency
    Quarterly: Frequency
    BiMonthly: Frequency
    Monthly: Frequency
    Weekly: Frequency
    Daily: Frequency
    Once: Frequency

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The canonical period code (``"6M"``), or ``"ONCE"``."""
    @staticmethod
    def members() -> list["Frequency"]:
        """Every named member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "Frequency":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class Period:
    """A tenor: a signed count of days, weeks, months or years, or the whole
    term. ``Period("3M")`` or ``Period(3, "M")``. Equality and hashing are by
    duration (``Period("12M") == Period("1Y")``); ordering is by duration where
    it is decidable and raises ``ValueError`` where it is not (``1M`` against
    ``30D``); ``+`` and ``-`` combine tenors of one unit family. Every tenor or
    frequency parameter takes one beside its spelling."""

    def __init__(self, spelling_or_count: str | int, unit: PeriodUnit | str | None = None) -> None: ...
    @staticmethod
    def parse(spelling: str) -> Period:
        """A tenor from its spelling, in any case: ``Period.parse("3m")`` is
        ``Period("3M")``. A spelling that is not one tenor is refused."""
    @property
    def multiplier(self) -> int:
        """The signed count."""
    @property
    def unit(self) -> PeriodUnit:
        """The unit code: ``"D"``, ``"W"``, ``"M"``, ``"Y"`` or ``"T"``."""
    def in_months(self) -> int | None:
        """The length in whole months, or ``None`` for days, weeks or the term."""
    def in_days(self) -> int | None:
        """The length in days, or ``None`` for months, years or the term."""
    def normalize(self) -> Period:
        """The same tenor in the largest unit that states it exactly."""
    def __str__(self) -> str: ...
    def __hash__(self) -> int: ...
    def __eq__(self, other: object) -> bool: ...
    def __lt__(self, other: Period) -> bool: ...
    def __le__(self, other: Period) -> bool: ...
    def __gt__(self, other: Period) -> bool: ...
    def __ge__(self, other: Period) -> bool: ...
    def __add__(self, other: Period) -> Period: ...
    def __sub__(self, other: Period) -> Period: ...

class JointCalendarRule:
    """How a joint calendar combines its members: ``JoinHolidays`` (a holiday in
    any member is a holiday) or ``JoinBusinessDays`` (a business day in any
    member is a business day)."""

    JoinHolidays: JointCalendarRule
    JoinBusinessDays: JointCalendarRule

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["JointCalendarRule"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "JointCalendarRule":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class RollConvention:
    """Where a period boundary sits inside its month.

    A named member, or a day of the month from ``RollConvention.day(n)``
    (1 to 30). The core's ``None`` (no roll) is the member ``Unadjusted``.
    Every parameter that takes a roll takes the member or its spelling
    (``"EOM"``, ``"15"``); a member is not equal to its string."""

    Eom: RollConvention
    Imm: RollConvention
    ImmTwentieth: RollConvention
    Frn: RollConvention
    Unadjusted: RollConvention

    def __init__(self, spelling: str) -> None: ...
    @staticmethod
    def day(day: int) -> RollConvention:
        """A roll on the `day`th of the month, from 1 to 30."""
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The roll code (`"EOM"`, `"15"`)."""
    @staticmethod
    def members() -> list["RollConvention"]:
        """Every named member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "RollConvention":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class Schedule:
    """A generated set of calculation-period boundary dates."""

    def __len__(self) -> int: ...
    def dates(self) -> list[datetime.date]:
        """The boundary dates, ascending. `n` boundaries delimit `n - 1` periods."""
    def periods(self) -> list[tuple[datetime.date, datetime.date]]:
        """The periods as `(start, end)` pairs."""
    @staticmethod
    def from_dates(dates: list[datetime.date | str]) -> Schedule:
        """A schedule from boundary dates **stated verbatim** — no calendar, no
        roll, no business-day adjustment.

        A stated boundary has already had all three applied by whoever stated
        it, so this is the entry point for a schedule read off a confirm or
        another system's output, where `schedule()` is the one for a schedule
        generated from conventions.

        Unconventional dates are not refused — a boundary on a weekend, or
        periods of unequal length, are what stating dates is for. Raises
        `ValueError` only where the list is ill-formed: fewer than two dates, a
        descending pair, or a repeated date.
        """
    def payment_dates(
        self,
        lag_days: int,
        calendar: Calendar,
        business_day_convention: BusinessDayConvention | str = "FOLLOWING",
    ) -> list[datetime.date]:
        """The payment date of every period under a `lag_days` business-day lag on
        `calendar` — one date per period, so one fewer than `dates()`.

        The schedule carries no lag of its own. When a period pays belongs to
        the coupon: two legs sharing one schedule may pay under different lags
        against different calendars, so the lag is given here rather than
        stored. A lag of 0 returns each period's accrual end.

        This is the same operation a leg computes its payment dates by, so these
        are the dates an instrument on this schedule and this lag reports in its
        cashflow records.
        """

def schedule(
    effective: datetime.date | str,
    termination: datetime.date | str,
    frequency: Frequency | Period | str,
    calendar: Calendar,
    business_day_convention: BusinessDayConvention | str = "MODFOLLOWING",
    roll_convention: RollConvention | str = "NONE",
    stub: StubPeriodType | str = "ShortInitial",
    end_of_month: bool = False,
    terminal_business_day_convention: BusinessDayConvention | str | None = None,
    date_generation: DateGenerationRule | str | None = None,
    *,
    first_regular_start: datetime.date | str | None = None,
    last_regular_end: datetime.date | str | None = None,
) -> Schedule:
    """Period boundaries from `effective` to `termination` every `frequency`,
    each measured from one fixed anchor and adjusted by the convention.

    With `end_of_month` set and a seed on or after its month's last business
    day, every interior boundary is rolled to the *calendar* last day of its
    month (the FpML `EOM` roll) and the convention then adjusts it like any
    other boundary: on a Saturday 31 January, `"Following"` gives Monday
    2 February, `"ModFollowing"` Friday 30 January, and `"None"` keeps the
    Saturday. The endpoints are not moved to a month end, but they are
    adjusted like every boundary: `effective` by the convention, and
    `termination` by `terminal_business_day_convention` (the convention when
    that is unset).
    `Calendar.advance` under the same flag is the money-market end/end rule
    and lands on the last business day instead.

    Whichever roll applies, it is applied to each boundary before the stop
    test, so no rolled boundary lands on or past the termination: the dates
    are strictly ascending and a long stub merges the two rolled periods it
    names.

    `first_regular_start` and `last_regular_end` state the stub dates (FpML's
    `firstRegularPeriodStartDate` / `lastRegularPeriodEndDate`): the regular periods run between them, a
    front stub from `effective` and a back stub to `termination`; state both
    for a double stub. Either raises `ValueError` outside the term or out of
    order, and does not combine with `date_generation="Cds"`."""
def add_period(date: datetime.date | str, tenor: Period | str) -> datetime.date:
    """Adds a tenor to a date by calendar arithmetic — no calendar, no adjustment.
    Month and year steps clamp into short months (31 Jan + 1M = 28 Feb).
    """
def meeting_dates(
    bank: CentralBank | str | None,
    start: datetime.date | str,
    end: datetime.date | str,
    *,
    schedule: MeetingSchedule | None = None,
) -> list[datetime.date]:
    """The dates `bank`'s policy decisions take effect between `start` and
    `end` inclusive — where a step curve's meeting knots land — from the seeded
    schedule (`"FED"`, `"ECB"`, `"BOE"`). A `schedule` states its own bank, so
    it is given with `None` for `bank`; both together raise `ValueError`."""

class MeetingSchedule:
    """A central bank's schedule: its published decision days, with the date
    each takes effect derived by the bank's rule — the Fed the next business
    day, the ECB the following Wednesday, the Bank of England the decision
    day. Pinned on a market with `MarketContext.with_meetings`; `seeded(bank)`
    is the embedded 2026 schedule the market uses where none is pinned."""

    def __init__(self, bank: CentralBank | str, decisions: list[datetime.date | str]) -> None: ...
    @staticmethod
    def seeded(bank: CentralBank | str) -> MeetingSchedule:
        """The embedded schedule of `bank` (`"FED"`, `"ECB"`, `"BOE"`); any
        other bank raises `ValueError` naming the seeded ones."""
    def bank(self) -> CentralBank:
        """The deciding bank."""
    def decisions(self) -> list[datetime.date]:
        """The decision days, ascending."""
    def effective_dates(self) -> list[datetime.date]:
        """The date each decision takes effect, ascending."""
def turn_dates(period: TurnPeriod | str, start: datetime.date | str, end: datetime.date | str) -> list[datetime.date]:
    """The turn-of-period dates after `start` and up to `end`: every 31 December
    for `"YearEnd"`, every quarter end for `"QuarterEnd"`."""
def lagged_observation(date: datetime.date | str, lag_months: int) -> datetime.date:
    """The observation date a lag of `lag_months` puts before `date` — where an
    inflation swap reads the index, and therefore where its calibration instrument's pillar sits.
    """
def last_day_of_month(date: datetime.date | str) -> datetime.date:
    """The last **calendar** day of `date`'s month, blind to weekends and holidays.
    The business month end is `Calendar.last_business_day_of_month`.
    """
def set_data_source(source: object | None) -> None:
    """Sets the process-wide default data source — any object with
    `fetch(demand, as_of)`, and `recipes(ask)` where it serves recipes — or,
    with `None`, clears it. A market copies it when built."""
def data_source() -> object | None:
    """The process-wide default data source — the object `set_data_source` was
    given — or `None` where none is set. What a market built now would fetch
    from; a market's own is `MarketContext.data_source()`."""
def ingest_calendars(source: list[CalendarSpec] | object) -> None:
    """Binds every calendar `source` states — a list of `CalendarSpec`, or any
    object with `calendars()` — process-wide. An ingested calendar overrides a
    shipped centre of the same code for every later lookup; a trade drafted
    before keeps its dates. Ingest before drafting."""
def ingested_calendars() -> list[str]:
    """The codes ingested this process, sorted."""
def registered_calendars() -> Records:
    """Every calendar helixio ships, sorted by code: records with the columns
    ``code``, ``name`` and ``weekend``, the weekend as weekday names joined by
    a comma. Calendars ingested in the process are not in it."""
def conventional_pair(pair: str) -> str:
    """The conventional quotation of a currency pair, as a demand lists it:
    ``conventional_pair("USD/EUR")`` is ``"EUR/USD"``. The pair is spelled
    ``"EUR/USD"`` or ``"EURUSD"``, in either orientation.

    What a source keying its spots by pair asks: a demand names each spot under
    this spelling and no other. Text that names no two currencies raises
    ``ValueError``."""
def locator(locator: str | datetime.date) -> str:
    """The canonical spelling of a locator, where a quote sits on its curve: a
    tenor (``"5Y"``), a date, a contract code (``"SEP27"``) or a window
    (``"SEP27 - DEC27"``).

    Accepts exactly what ``MarketData`` accepts as a strip pillar's locator and
    refuses anything else with the ``ValueError`` ``MarketData`` raises for it,
    so a source checks its own keys without building an answer."""
def listed_future_id(contract: str) -> tuple[str, str, int, int]:
    """A listed-future contract code read into ``(exchange, root, year,
    month)``: ``listed_future_id("CBOT-ZN-2027-03")`` is ``("CBOT", "ZN", 2027,
    3)``.

    Accepts exactly the codes a demand lists under ``future_prices`` and
    ``MarketData`` carries, and refuses anything else with a ``ValueError``
    naming the part at fault: the shape, the exchange, the root, the year or
    the month."""
def roll(date: datetime.date | str, roll_convention: RollConvention | str) -> datetime.date:
    """Snaps `date` to the day of the month a roll convention names, staying inside
    `date`'s own month. A day-of-month roll clamps: 31 in February lands on the
    28th or 29th.
    """
def nth_weekday(n: int, weekday: DayOfWeek | str, year: int, month: int) -> datetime.date | None:
    """The `n`th `weekday` in a month, counting from one. `None` where the month
    holds no such day — most months have four of each weekday and some five.
    """
def next_weekday(date: datetime.date | str, weekday: DayOfWeek | str) -> datetime.date:
    """The first `weekday` on or after `date`. Calendar-blind: may be a holiday."""
def is_imm_date(date: datetime.date | str, cycle: ImmCycle | str = "quarterly") -> bool:
    """Whether `date` is an IBOR-IMM date — the third Wednesday of a cycle month.
    The quarterly cycle admits only March, June, September and December.
    """
def imm_date(year: int, month: int, cycle: ImmCycle | str = "quarterly") -> datetime.date:
    """The IBOR-IMM date of `month` in `year`, the third Wednesday. A month
    outside `cycle` raises `ValueError`."""
def next_imm_date(date: datetime.date | str, cycle: ImmCycle | str = "quarterly") -> datetime.date:
    """The next IBOR-IMM date strictly after `date`: an IMM date rolls to the
    following one.
    """
def prior_imm_date(date: datetime.date | str, cycle: ImmCycle | str = "quarterly") -> datetime.date:
    """The prior IBOR-IMM date strictly before `date`: an IMM date rolls to the
    preceding one.
    """
def imm_code_of(date: datetime.date | str) -> str | None:
    """The IMM code naming `date` (`"JUN27"`), or `None` where `date` is not a
    third Wednesday or its year is outside the 2000–2099 window a two-digit
    code can spell.
    """
def imm_code_to_dates(
    code: str, cycle: ImmCycle | str = "quarterly"
) -> tuple[datetime.date, datetime.date]:
    """The unadjusted `(start, end)` reference period an IMM code names — the
    period of the futures contract it names, as a futures template's
    `reference_period` reads it, and the inverse of `imm_code_of`, which
    renders the `start`.

    `start` is the third Wednesday of the code's own month; `end` is the third
    Wednesday of the next IMM in `cycle`. Raises `ValueError` naming the
    code where it is not `MMM` + `YY`, its year falls outside 2000–2099, or the
    quarterly cycle is asked for a month it does not admit.
    """
def next_cds_imm_date(date: datetime.date | str) -> datetime.date:
    """The next CDS-IMM date strictly after `date` — the 20th of the next March,
    June, September or December; a CDS-IMM date rolls to the following one. A
    calendar date, never adjusted.
    """
def prior_cds_imm_date(date: datetime.date | str) -> datetime.date:
    """The prior CDS-IMM date strictly before `date`: a CDS-IMM date rolls to the
    preceding one.
    """
def cds_standard_maturity(trade_date: datetime.date | str, tenor: Period | str) -> datetime.date:
    """The CDS2015 standard maturity of a CDS of `tenor` traded on
    `trade_date`. `tenor` is a `Period` or its spelling, a positive whole
    number of months up to 200 years: `"5Y"`, or `"6M"` for a sub-annual point.
    """
def parse_forward_tenor(spelling: str) -> tuple[Period | None, Period]:
    """The forward start (``None`` for a term from spot) and the tenor of a
    ``<forward-start><tenor>`` spelling: ``"2y2y"`` is ``(Period("2Y"),
    Period("2Y"))`` and ``"10Y"`` is ``(None, Period("10Y"))``."""

class StatedCashflow:
    """One ``paymentCalculationPeriod`` a FpML stream's ``cashflows`` block
    states: the dates and notional the document itself says the stream pays."""

    @property
    def stream(self) -> int:
        """The one-based swap stream the row belongs to, in document order."""
    @property
    def payment_date(self) -> datetime.date:
        """The adjusted payment date."""
    @property
    def accrual_start(self) -> datetime.date:
        """The adjusted start of the first calculation period."""
    @property
    def accrual_end(self) -> datetime.date:
        """The adjusted end of the last calculation period."""
    @property
    def notional(self) -> float | None:
        """The notional, where the document states one."""
    @property
    def fixing_dates(self) -> list[datetime.date]:
        """The adjusted fixing dates, one per rate observation, in document order."""

class FpmlBook:
    """What `Book.from_fpml` read: the book, and what was not booked."""

    @property
    def book(self) -> Book:
        """The trades that read, as one book: the same book on every reading."""
    @property
    def refusals(self) -> Records:
        """The trades and documents that did not read, in reading order:
        `source, position, trade, element, reason`."""
    def __repr__(self) -> str: ...

class FpmlTrade:
    """A trade read from an FpML 5 confirmation document."""

    def instrument(self) -> Instrument:
        """The instrument the product was read into."""
    def trade_date(self) -> datetime.date:
        """The trade date from the trade header."""
    def leg_of_stream(self) -> list[int]:
        """The zero-based index into the stream instrument's legs each
        one-based stream was read into: a swap orders its legs by role, not as
        the document orders its streams."""
    def stated_cashflows(self) -> list[StatedCashflow]:
        """Every stream's stated cashflow rows, in document order; empty where
        no stream carries a ``cashflows`` block."""
    def cashflows_match_parameters(self) -> bool | None:
        """Whether the document claims its stated cashflows match its
        parameters, or ``None`` where no stream states the flag."""
    def id(self) -> str | None:
        """The reporting party's trade identifier, or the first the header
        states, or `None`."""
    def reporting_party(self) -> str:
        """The reporting party's `id` attribute."""
    def counterparty(self) -> str | None:
        """The counterparty's `id` attribute, or `None` where the product names
        no other party."""
    def components(self) -> list[tuple[str, Instrument, float]]:
        """Every component the trade books as `(suffix, instrument, quantity)`,
        the product first: its suffix empty, then `/fee/1`, `/premium/1`, ..."""
    def underlying(self) -> Instrument | None:
        """The swap a swaption or a cancelable swap is written on, or `None`."""
    def stream_instrument(self) -> Instrument:
        """The instrument whose legs the swap streams were read into: the
        underlying of a wrapper, the product otherwise. ``leg_of_stream``
        indexes its legs."""

def fpml_complete(text: str, market: MarketContext) -> str:
    """Completes the first trade's stated cashflows in an FpML 5 confirmation
    document with their values on ``market``, and returns the document's text.

    Every stated row still owed gains its days, year fraction, rates,
    forecast amount, discount factor and present value, and every stated
    principal exchange its discount factor and present value. Nothing else in
    the text changes. A stream without a ``cashflows`` block is left alone. A
    document the reader refuses, a stream whose stated rows do not pair with
    the coupons helixio generates, a document already carrying such values,
    and a market that cannot price the trade raise ``ValueError`` naming why."""

def fpml_read(text: str) -> FpmlTrade:
    """Reads the first trade of an FpML 5 confirmation document from its text.

    The first party in the document is the reporting party: a stream it pays
    is a paid leg. A swaption or a cancelable swap is read as the option or
    callable swap it is, its swap kept as `underlying()`. Anything the reader
    does not understand — another namespace, a missing element, an element
    that changes the economics, an index the registry does not carry — raises
    ``ValueError`` naming it."""

def fpml_read_all(
    text: str,
    *,
    party: str | None = None,
    counterparties: list[Counterparty] | None = None,
    credit: dict[str, str] | None = None,
    securities: dict[str, FixedRateBond] | None = None,
) -> list[FpmlTrade | ValueError]:
    """Reads every trade of an FpML 5 confirmation document, in document order,
    as `party` (a party's `id` attribute or any of its `partyId` values; the
    first party where omitted). `counterparties` is the master each trade's
    CSA is resolved from; `credit` maps a reference entity's identifier or
    name to its identity spelled `ENTITY/SENIORITY/DOCCLAUSE/CCY`;
    `securities` maps a security identifier, as the document states it, to
    the bullet ``FixedRateBond`` a bond option or repo references.

    Returns one entry per trade: the read ``FpmlTrade``, or the
    ``ValueError`` its refusal raises, not raised. A document that cannot be
    read at all, or a `party` matching no party or several, raises
    ``ValueError``."""

class StubPeriodType:
    """Where a schedule's irregular period falls and whether it is short or long:
    ``ShortInitial``, ``LongInitial``, ``ShortFinal`` or ``LongFinal``."""

    ShortInitial: StubPeriodType
    LongInitial: StubPeriodType
    ShortFinal: StubPeriodType
    LongFinal: StubPeriodType

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["StubPeriodType"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "StubPeriodType":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class TurnPeriod:
    """Which period ends a step curve's turns sit on: every ``YearEnd``, or every
    ``QuarterEnd``."""

    YearEnd: TurnPeriod
    QuarterEnd: TurnPeriod

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["TurnPeriod"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "TurnPeriod":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class PeriodUnit:
    """The unit a tenor counts in: ``Day``, ``Week``, ``Month``, ``Year``, or the whole
    ``Term`` as one period. Coded ``D``, ``W``, ``M``, ``Y``, ``T``."""

    Day: PeriodUnit
    Week: PeriodUnit
    Month: PeriodUnit
    Year: PeriodUnit
    Term: PeriodUnit

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["PeriodUnit"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "PeriodUnit":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class IborProjection:
    """The window an IBOR coupon forwards over: the index's own tenor from the
    period start (``IndexTenor``), or the coupon's accrual period (``AccrualPeriod``,
    a par coupon)."""

    IndexTenor: IborProjection
    AccrualPeriod: IborProjection

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["IborProjection"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "IborProjection":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class FixingWindowRule:
    """A fixing window the index states, where a ``(start, end)`` pair is not
    given: between the value dates of the accrual's two ends (``ValueDates``), or
    from the start's value date over the index's tenor (``IndexTenor``)."""

    ValueDates: FixingWindowRule
    IndexTenor: FixingWindowRule

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["FixingWindowRule"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "FixingWindowRule":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class SwapLeg:
    """Which leg of a single-currency swap template a convention is restated on:
    ``Fixed`` or ``Float``."""

    Fixed: SwapLeg
    Float: SwapLeg

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["SwapLeg"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "SwapLeg":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class Compounding:
    """How a rate becomes a discount factor: ``Simple``, ``Continuous``, or
    ``Compounded`` at a frequency. Apart from ``AccrualCompounding``, which says how
    a coupon's resets combine."""

    Simple: Compounding
    Continuous: Compounding
    Compounded: Compounding

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["Compounding"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "Compounding":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class AccrualBias:
    """The ISDA standard model's accrual-on-default bias: the model's ``HalfDay``,
    or ``NoBias`` (code ``none``)."""

    HalfDay: AccrualBias
    NoBias: AccrualBias

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["AccrualBias"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "AccrualBias":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class ForwardsInCouponPeriod:
    """How the ISDA standard model reads forwards inside a coupon period:
    ``Piecewise`` at the curve's nodes, or ``Flat`` across the period."""

    Piecewise: ForwardsInCouponPeriod
    Flat: ForwardsInCouponPeriod

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["ForwardsInCouponPeriod"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "ForwardsInCouponPeriod":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class NumericalFix:
    """How the ISDA standard model handles a near-zero exponent: ``Automatic``,
    the ``Taylor`` expansion always, or ``NoFix`` (code ``none``)."""

    Automatic: NumericalFix
    Taylor: NumericalFix
    NoFix: NumericalFix

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["NumericalFix"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "NumericalFix":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class SettlementDateFlows:
    """Whether a premium paid on the settlement date counts: ``Exclude`` (the
    standard model) or ``Include``."""

    Exclude: SettlementDateFlows
    Include: SettlementDateFlows

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["SettlementDateFlows"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "SettlementDateFlows":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class CreditIndexFamily:
    """A credit index family: ``CdxNaIg``, ``CdxNaHy``, ``ItraxxEurope`` or
    ``ItraxxXover``."""

    CdxNaIg: CreditIndexFamily
    CdxNaHy: CreditIndexFamily
    ItraxxEurope: CreditIndexFamily
    ItraxxXover: CreditIndexFamily

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["CreditIndexFamily"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "CreditIndexFamily":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class CreditQuoteKind:
    """How a credit ladder's quote is stated: a par ``Spread``, a ``Quoted``
    (conventional) spread beside a standard coupon, or an ``Upfront``."""

    Spread: CreditQuoteKind
    Quoted: CreditQuoteKind
    Upfront: CreditQuoteKind

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["CreditQuoteKind"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "CreditQuoteKind":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class Seniority:
    """The tier of debt a credit contract references or a bond is."""

    SeniorSec: Seniority
    SeniorUnSec: Seniority
    SeniorLossAbsorbingCapacity: Seniority
    SubTier1: Seniority
    SubTier2: Seniority
    SubLowerTier2: Seniority
    SubTier3: Seniority
    Other: Seniority

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["Seniority"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "Seniority":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class DocClause:
    """The ISDA 2014 restructuring clause a single name trades under: ``CR14``,
    ``MR14``, ``MM14`` or ``XR14``."""

    CR14: DocClause
    MR14: DocClause
    MM14: DocClause
    XR14: DocClause

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["DocClause"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "DocClause":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class BondMeasure:
    """What a bond quote is a quote of: its ``CleanPrice``, ``DirtyPrice``, ``Yield``
    or ``Spread``."""

    CleanPrice: BondMeasure
    DirtyPrice: BondMeasure
    Yield: BondMeasure
    Spread: BondMeasure

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["BondMeasure"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "BondMeasure":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class CouponType:
    """A bond's coupon type in its security record: ``Fixed``, ``Float`` or ``Struct``."""

    Fixed: CouponType
    Float: CouponType
    Struct: CouponType

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["CouponType"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "CouponType":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class QuoteUnits:
    """The units a security's price is quoted in: ``PercentOfPar``, an ``Amount``,
    or ``BasisPoints``."""

    PercentOfPar: QuoteUnits
    Amount: QuoteUnits
    BasisPoints: QuoteUnits

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["QuoteUnits"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "QuoteUnits":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class StreetYieldConvention:
    """A security record's street yield convention: ``Default``, ``UsStreet``,
    ``DeGovt`` or ``UkGilt``."""

    Default: StreetYieldConvention
    UsStreet: StreetYieldConvention
    DeGovt: StreetYieldConvention
    UkGilt: StreetYieldConvention

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["StreetYieldConvention"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "StreetYieldConvention":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class Dimension:
    """A label a trade carries in a book: its ``Name``, or one of the five
    dimensions a portfolio groups by."""

    Name: Dimension
    Portfolio: Dimension
    Desk: Dimension
    Business: Dimension
    TradingLocation: Dimension
    AccountingTreatment: Dimension

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["Dimension"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "Dimension":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class QuantityKind:
    """The kind of quote a sensitivity is to, which a book's ``Scales`` state a
    default scale for."""

    Rate: QuantityKind
    Spread: QuantityKind
    Vol: QuantityKind
    Recovery: QuantityKind
    Correlation: QuantityKind
    Fx: QuantityKind
    Price: QuantityKind

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["QuantityKind"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "QuantityKind":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class AssetClass:
    """The asset class a preset belongs to."""

    Rates: AssetClass
    Credit: AssetClass
    Fx: AssetClass
    Inflation: AssetClass
    Equity: AssetClass

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["AssetClass"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "AssetClass":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class CarryRollLeg:
    """One leg of a carry-and-roll report: ``Cash``, ``Carry``, ``Roll`` or their
    ``Total``."""

    Cash: CarryRollLeg
    Carry: CarryRollLeg
    Roll: CarryRollLeg
    Total: CarryRollLeg

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["CarryRollLeg"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "CarryRollLeg":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class MarketKind:
    """The kind of input a market holds, as ``MarketContext.contents()`` lists it
    and ``MarketContext.has`` asks for it."""

    Discount: MarketKind
    Projection: MarketKind
    Repo: MarketKind
    SecuritySpread: MarketKind
    Credit: MarketKind
    Inflation: MarketKind
    Fixing: MarketKind
    Fx: MarketKind
    FxVol: MarketKind
    SwaptionVol: MarketKind
    BondYieldVol: MarketKind
    CapVol: MarketKind
    CreditVol: MarketKind
    YoyInflationVol: MarketKind
    CpiInflationVol: MarketKind
    FutureOptionVol: MarketKind
    EquityVol: MarketKind
    Recovery: MarketKind
    BaseCorrelation: MarketKind
    CmsSpreadCorrelation: MarketKind
    BasketCorrelation: MarketKind
    RecoveryFloor: MarketKind
    CopulaDof: MarketKind
    FuturePrice: MarketKind
    EquitySpot: MarketKind
    Watched: MarketKind
    Security: MarketKind
    BondQuote: MarketKind

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["MarketKind"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "MarketKind":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class Role:
    """What a recipe segment's template builds: the role its calibration instruments play in the
    curve."""

    Deposit: Role
    PolicyPath: Role
    Futures: Role
    ParSwaps: Role
    FxSwaps: Role
    Basis: Role
    FixedFloatXccy: Role
    Ndf: Role
    Nds: Role
    TenorBasis: Role

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["Role"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "Role":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class Overlap:
    """What a recipe does where two segments' calibration instruments overlap: ``Trim`` the later
    segment, ``Refuse``, or ``Allow`` both."""

    Trim: Overlap
    Refuse: Overlap
    Allow: Overlap

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["Overlap"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "Overlap":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class FuturesExchange:
    """The exchange a listed future trades on, the first part of its spelling:
    ``Cbot``, ``Cme``, ``Eurex`` or ``Ice``."""

    Cbot: FuturesExchange
    Cme: FuturesExchange
    Eurex: FuturesExchange
    Ice: FuturesExchange

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["FuturesExchange"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "FuturesExchange":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class SabrParameter:
    """A SABR surface's quoted parameter: ``AtmVol``, ``Rho`` or ``Nu``."""

    AtmVol: SabrParameter
    Rho: SabrParameter
    Nu: SabrParameter

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["SabrParameter"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "SabrParameter":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class SabrRegistry:
    """Which market registry a SABR surface is filed in: ``Swaption`` or ``Cap``."""

    Swaption: SabrRegistry
    Cap: SabrRegistry

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["SabrRegistry"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "SabrRegistry":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class AtmConvention:
    """What an FX vol template's at-the-money quote is struck at:
    ``DeltaNeutral``."""

    DeltaNeutral: AtmConvention

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["AtmConvention"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "AtmConvention":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class ButterflyForm:
    """How an FX vol template's butterfly is quoted: the ``Smile`` strangle, or
    the ``Broker`` (market) strangle."""

    Smile: ButterflyForm
    Broker: ButterflyForm

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["ButterflyForm"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "ButterflyForm":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class StubRule:
    """How a stub period reads its index: ``StubRule.OwnAccrual`` (over its own
    accrual), ``StubRule.IndexTenor`` (the index's full tenor from its start),
    or ``StubRule.interpolated(shorter, longer)`` between two registered term
    indices (ISDA 2006 section 8.3). Equal and hashable by value."""

    OwnAccrual: StubRule
    IndexTenor: StubRule

    def __init__(self, spelling: str) -> None: ...
    @staticmethod
    def interpolated(shorter: str, longer: str) -> StubRule:
        """A stub paying the day-weighted blend of two registered term
        indices, the designated maturities next shorter and next longer than
        the stub."""
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The rule's code: `own_accrual`, `index_tenor` or `interpolated`."""
    @staticmethod
    def members() -> list["StubRule"]:
        """Every rule a word names, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "StubRule":
        """The rule a spelling names, or `ValueError` listing the accepted
        ones."""
    def __eq__(self, other: object) -> bool: ...
    def __hash__(self) -> int: ...

class JacobianEngine:
    """Which engine built a calibration's Jacobian: ``JacobianEngine.Lanes``,
    the tape-free forward passes, or the reverse engine, one recording read
    back in ``sweeps()`` sweeps. Read from `Calibration.jacobian_engine()`; a
    caller never chooses it. Equal and hashable by value."""

    Lanes: JacobianEngine

    def __str__(self) -> str: ...
    def code(self) -> str:
        """The engine's code: `lanes` or `reverse`."""
    def sweeps(self) -> int | None:
        """How many reverse sweeps the read-back took; `None` for the lanes."""
    def __eq__(self, other: object) -> bool: ...
    def __hash__(self) -> int: ...

class QuoteKind:
    """Which quantity a calibration instrument's quote is: ``QuoteKind.Par`` (a par rate),
    ``QuoteKind.Spread``, or a price, whose ``money_per_quote()`` scales the
    quote to the instrument's money. Read from `CalibrationInstrument.kind()`; the constructor
    that built the calibration instrument decides it. Equal and hashable by value."""

    Par: QuoteKind
    Spread: QuoteKind

    def __str__(self) -> str: ...
    def code(self) -> str:
        """The kind's code: `par`, `spread` or `priced`."""
    def money_per_quote(self) -> float | None:
        """Money per unit of quote, where the quote is a price; `None`
        otherwise."""
    def settlement(self) -> datetime.date | None:
        """The date a price is for, where one is stated; `None` otherwise."""
    def __eq__(self, other: object) -> bool: ...
    def __hash__(self) -> int: ...

class CouponTreatment:
    """What happens to a coupon the collateral pays inside a repo's term:
    manufactured back as it falls due (``Classic``), or carried to the far leg and
    netted there (``BuySellBack``)."""

    Classic: CouponTreatment
    BuySellBack: CouponTreatment

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["CouponTreatment"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "CouponTreatment":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class LoanCollateral:
    """What a securities loan is collateralised with: other ``Securities``, which
    value nothing on the loan, or ``Cash``, valued as the repo at the rebate."""

    Securities: LoanCollateral
    Cash: LoanCollateral

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["LoanCollateral"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "LoanCollateral":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class BasketMethod:
    """How a Bermudan swaption's calibration basket is chosen: co-terminal
    at-the-money swaptions (``Naive``), or matched on delta and gamma
    (``DeltaGamma``)."""

    Naive: BasketMethod
    DeltaGamma: BasketMethod

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["BasketMethod"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "BasketMethod":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class XccyLegSide:
    """Which leg of a cross-currency template is meant: ``Leg1`` or ``Leg2``. A
    method that takes one also takes the leg's currency as a string."""

    Leg1: XccyLegSide
    Leg2: XccyLegSide

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["XccyLegSide"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "XccyLegSide":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class TemplateFamily:
    """The family a template belongs to: which product its conventions draft."""

    Ois: TemplateFamily
    MeetingOis: TemplateFamily
    Vanilla: TemplateFamily
    Zcs: TemplateFamily
    Xccy: TemplateFamily
    FxSwap: TemplateFamily
    FxVol: TemplateFamily
    Cds: TemplateFamily
    CreditIndex: TemplateFamily
    Deposit: TemplateFamily
    Future: TemplateFamily
    Fra: TemplateFamily
    TenorBasis: TemplateFamily
    Trs: TemplateFamily
    Bond: TemplateFamily
    Swaption: TemplateFamily
    Ndf: TemplateFamily
    Nds: TemplateFamily
    FutureOption: TemplateFamily
    Ndo: TemplateFamily
    Repo: TemplateFamily
    FloatFloatSwaption: TemplateFamily
    ConvertibleBond: TemplateFamily
    CatastropheBond: TemplateFamily

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    def label(self) -> str:
        """The family's name as prose — what a catalogue row and a refusal
        print (`"OIS"`, `"zero-coupon swap"`)."""
    @staticmethod
    def members() -> list["TemplateFamily"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "TemplateFamily":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class IndexKind:
    """Which kind of index a registry entry is: ``Overnight``, ``Ibor`` (a term
    rate), ``Fx`` or ``Price`` (inflation)."""

    Overnight: IndexKind
    Ibor: IndexKind
    Fx: IndexKind
    Price: IndexKind

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["IndexKind"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "IndexKind":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class ColumnKind:
    """The kind of value a ``Records`` column holds: ``Text``, ``Number`` or ``Date``."""

    Text: ColumnKind
    Number: ColumnKind
    Date: ColumnKind

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["ColumnKind"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "ColumnKind":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class ReferenceKind:
    """What a trade document refers to in a master the caller supplies: a
    ``Counterparty``, a ``Security``, or a credit trade's ``CreditReference``."""

    Counterparty: ReferenceKind
    Security: ReferenceKind
    CreditReference: ReferenceKind

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["ReferenceKind"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "ReferenceKind":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class RepoTier:
    """Which tier of the repo resolution supplied a deliverable's carry curve: the
    ``Security`` itself, its repo ``Group``, or the ``Currency``'s general collateral."""

    Security: RepoTier
    Group: RepoTier
    Currency: RepoTier

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["RepoTier"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "RepoTier":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class ProductKind:
    """Which product an instrument is: one member per product the library books,
    coded by the product's name (``VanillaSwap``, ``CreditDefaultSwap``)."""

    VanillaSwap: ProductKind
    OvernightIndexedSwap: ProductKind
    CreditDefaultSwap: ProductKind
    CallableBond: ProductKind
    FxForward: ProductKind
    CurvePin: ProductKind
    InterestRateCapFloor: ProductKind
    CmsSwap: ProductKind
    FxSwap: ProductKind
    FxOption: ProductKind
    BondForward: ProductKind
    BondFuturePosition: ProductKind
    BondTotalReturnSwap: ProductKind
    Repo: ProductKind
    OpenRepo: ProductKind
    SecuritiesLoan: ProductKind
    TriPartyRepo: ProductKind
    CrossCurrencyAssetSwap: ProductKind
    ForwardRateAgreement: ProductKind
    ZeroCouponBond: ProductKind
    RateFuture: ProductKind
    ZeroCouponSwap: ProductKind
    ZeroCouponInflationSwap: ProductKind
    YoyInflationSwap: ProductKind
    TenorBasisSwap: ProductKind
    CrossCurrencySwap: ProductKind
    FloatingRateNote: ProductKind
    InflationLinkedBond: ProductKind
    IndexCreditDefaultSwap: ProductKind
    CreditLinkedNote: ProductKind
    CreditLinkedSwap: ProductKind
    CreditDefaultSwapOption: ProductKind
    CdoTranche: ProductKind
    NthToDefaultSwap: ProductKind
    EuropeanSwaption: ProductKind
    BermudanSwaption: ProductKind
    BondOption: ProductKind
    PaymentInKindBond: ProductKind
    AssetSwap: ProductKind
    StructuredNote: ProductKind
    YoyInflationCapFloor: ProductKind
    ZeroCouponInflationCapFloor: ProductKind
    BondFutureOption: ProductKind
    RepackNote: ProductKind
    CallableSwap: ProductKind
    EquityTotalReturnSwap: ProductKind
    BasketOption: ProductKind
    EquityOption: ProductKind
    Fee: ProductKind
    MoneyMarket: ProductKind
    CreditLinkedMoneyMarket: ProductKind
    CallableMoneyMarket: ProductKind
    Straddle: ProductKind
    MortgagePool: ProductKind
    FloatFloatSwaption: ProductKind
    ConvertibleBond: ProductKind
    CatastropheBond: ProductKind
    ConfiguredCds: ProductKind
    FxExotic: ProductKind
    LatticeConvertible: ProductKind

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["ProductKind"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "ProductKind":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class CentralBank:
    """A central bank whose policy decisions date a step curve's meeting
    knots: ``CentralBank.Fed``, ``CentralBank.Ecb``, ``CentralBank.Boe``, or
    any other bank by its code, ``CentralBank("BOJ")``. The three named banks
    carry a seeded schedule. Equal and hashable by value."""

    Fed: CentralBank
    Ecb: CentralBank
    Boe: CentralBank

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The bank's code: `FED`, `ECB`, `BOE`, or the code it was spelled
        by."""
    @staticmethod
    def members() -> list["CentralBank"]:
        """The named banks, each with a seeded schedule."""
    @staticmethod
    def parse(spelling: str) -> "CentralBank":
        """The bank a spelling names; `ValueError` for an empty one."""
    def __eq__(self, other: object) -> bool: ...
    def __hash__(self) -> int: ...

class Position:
    """Long or short a security, a future or an option: ``Long`` holds it,
    ``Short`` sold or wrote it — for a note, its issuer."""

    Long: Position
    Short: Position

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["Position"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "Position":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class ProtectionSide:
    """Which side of credit protection: the ``Buyer`` pays the premium and is
    paid on default, the ``Seller`` the reverse."""

    Buyer: ProtectionSide
    Seller: ProtectionSide

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["ProtectionSide"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "ProtectionSide":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class TotalReturnSide:
    """Which side of a total return swap: the ``Receiver`` is paid the asset's
    return and pays the financing, the ``Payer`` the reverse."""

    Receiver: TotalReturnSide
    Payer: TotalReturnSide

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["TotalReturnSide"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "TotalReturnSide":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class BarrierAction:
    """What touching a barrier does to the option behind it: ``KnockIn`` brings
    it alive, ``KnockOut`` ends it."""

    KnockIn: BarrierAction
    KnockOut: BarrierAction

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["BarrierAction"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "BarrierAction":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

def mortgage_burnout(
    instrument: Instrument,
    curve: DiscountCurve,
    *,
    slow_share: float,
    slow_response: float,
    response: float,
    spread: float | None = None,
    price: float | None = None,
    volatility: float = 0.0,
    margin: float = 0.0,
) -> Records:
    """Two-cohort burnout. Supply spread or price and read per-period discounted slow share and payment PV per 100."""

def convertible_risk(
    instrument: Instrument,
    curve: DiscountCurve,
    spot: float,
    volatility: float,
    *,
    spreads: list[tuple[float, float]] | None = None,
    trigger: float | None = None,
    protection: float | None = None,
    grids: list[int] | None = None,
    spot_bump: float = 0.01,
) -> Records:
    """Reprice across grids using booked terms for omitted inputs. Spreads are (end year, forward spread). Trigger is a share price and protection a fraction."""

def fx_path_risk(
    kind: str,
    spot: float,
    strike: float,
    times: list[float],
    domestic: float,
    foreign: float,
    volatility: float,
    *,
    put: bool = False,
    history: list[float] | None = None,
    barrier: tuple[float, bool, bool] | None = None,
    second: tuple[float, float, float] | None = None,
    quanto: tuple[float, float, float] | None = None,
    correlation: float = 0.0,
    paths: int = 32768,
    seed: int = 42,
    bump: float = 0.01,
) -> Records:
    """Discrete FX price and Greeks with paired standard errors. Times are future year fractions. History holds realized fixings."""

class QadScalar:
    """A differentiable operand valid only during its QAD callback."""
    def __repr__(self) -> str: ...
    def __pos__(self) -> QadScalar: ...
    def __neg__(self) -> QadScalar: ...
    def __abs__(self) -> QadScalar: ...
    def __add__(self, x: QadScalar | float) -> QadScalar: ...
    def __radd__(self, x: QadScalar | float) -> QadScalar: ...
    def __sub__(self, x: QadScalar | float) -> QadScalar: ...
    def __rsub__(self, x: QadScalar | float) -> QadScalar: ...
    def __mul__(self, x: QadScalar | float) -> QadScalar: ...
    def __rmul__(self, x: QadScalar | float) -> QadScalar: ...
    def __truediv__(self, x: QadScalar | float) -> QadScalar: ...
    def __rtruediv__(self, x: QadScalar | float) -> QadScalar: ...
    def __pow__(self, x: QadScalar | float) -> QadScalar: ...
    def __rpow__(self, x: QadScalar | float) -> QadScalar: ...
    def __lt__(self, x: QadScalar | float) -> bool: ...
    def __le__(self, x: QadScalar | float) -> bool: ...
    def __gt__(self, x: QadScalar | float) -> bool: ...
    def __ge__(self, x: QadScalar | float) -> bool: ...

def derivative(f: Callable[[QadScalar], QadScalar | float], x: float) -> float:
    """Return the first derivative of a scalar formula at x."""

def second_derivative(f: Callable[[QadScalar], QadScalar | float], x: float) -> float:
    """Return the unscaled second derivative of a scalar formula at x."""

@overload
def exponential(x: float) -> float:
    """Return the exponential, preserving active derivatives."""

@overload
def exponential(x: QadScalar) -> QadScalar:
    """Return the exponential, preserving active derivatives."""

@overload
def ln(x: float) -> float:
    """Return the natural logarithm for positive inputs, preserving active derivatives."""

@overload
def ln(x: QadScalar) -> QadScalar:
    """Return the natural logarithm for positive inputs, preserving active derivatives."""

@overload
def sqrt(x: float) -> float:
    """Return the square root for nonnegative inputs, preserving active derivatives."""

@overload
def sqrt(x: QadScalar) -> QadScalar:
    """Return the square root for nonnegative inputs, preserving active derivatives."""

@overload
def sin(x: float) -> float:
    """Return the sine in radians, preserving active derivatives."""

@overload
def sin(x: QadScalar) -> QadScalar:
    """Return the sine in radians, preserving active derivatives."""

@overload
def cos(x: float) -> float:
    """Return the cosine in radians, preserving active derivatives."""

@overload
def cos(x: QadScalar) -> QadScalar:
    """Return the cosine in radians, preserving active derivatives."""

@overload
def normal_density(x: float) -> float:
    """Return the standard normal density, preserving active derivatives."""

@overload
def normal_density(x: QadScalar) -> QadScalar:
    """Return the standard normal density, preserving active derivatives."""

@overload
def normal_cdf(x: float) -> float:
    """Return the standard normal cumulative probability, preserving active derivatives."""

@overload
def normal_cdf(x: QadScalar) -> QadScalar:
    """Return the standard normal cumulative probability, preserving active derivatives."""

@overload
def normal_quantile(x: float) -> float:
    """Return the standard normal quantile for a probability strictly between zero and one, preserving active derivatives."""

@overload
def normal_quantile(x: QadScalar) -> QadScalar:
    """Return the standard normal quantile for a probability strictly between zero and one, preserving active derivatives."""

_Inputs = list[float] | tuple[float, ...]
_Formula = Callable[[tuple[QadScalar, ...]], QadScalar | float]
_Outputs = Callable[[tuple[QadScalar, ...]], list[QadScalar | float] | tuple[QadScalar | float, ...]]

def gradient(f: _Formula, x: _Inputs) -> list[float]:
    """Return the scalar gradient in input order."""

def value_and_gradient(f: _Formula, x: _Inputs) -> tuple[float, list[float]]:
    """Return the scalar value and ordered gradient from one callback."""

def jacobian(f: _Outputs, x: _Inputs) -> list[list[float]]:
    """Return one row per output with columns in input order."""

@overload
def directional_derivative(f: _Formula, x: _Inputs, v: _Inputs) -> float:
    """Return the scalar derivative along v."""

@overload
def directional_derivative(f: _Outputs, x: _Inputs, v: _Inputs) -> list[float]:
    """Return Jv in output order without forming the full Jacobian."""

def hessian(f: _Formula, x: _Inputs) -> list[list[float]]:
    """Return unscaled second derivatives in input order."""

def hessian_vector_product(f: _Formula, x: _Inputs, v: _Inputs) -> list[float]:
    """Return the product Hv without forming the dense Hessian."""
