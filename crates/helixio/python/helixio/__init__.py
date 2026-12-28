"""helixio — Python bindings for helixrs. Canonical import: ``import helixio as hlx``.

This package is the ``f64`` instantiation of the Rust core: it marshals and
does not calculate. Every name below is defined by the native extension
``helixio._core``; this file re-exports and adds nothing — a behaviour defined
here would be a behaviour with no Rust twin.

The surface is divided into these modules:

    bonds  calibration  credit  curves  dates
    fpml  fx  legs  linker  models  products
    qad  rates  risk  templates  vols

**The top level carries the containers, the errors and one session setting,**
``set_data_source`` with its reader ``data_source``, **and no other free
function.** A verb reachable at two
paths is one concept under two spellings, so a product is
``hlx.products.vanilla_swap`` and a curve is ``hlx.curves.DiscountCurve``.
The nouns a snippet opens with — the market, the book, the instrument — stay
here, because they are what the snippet is *about*.

**An attribute is something an object holds; a call is something it works
out.** The objects that do the work — the market, the book, an instrument, a
template, a curve — read through calls only, as their Rust twins do:
``market.as_of()``, ``book.market_context()``, ``template.code()``. A record,
which only carries what it was given — a ``Trade``, a ``Counterparty``, a
``Demand``, a ``Preset``, a ``Records`` table's ``columns`` — hands its fields
back as attributes and keeps calls for what it derives or converts
(``period.in_months()``, ``records.to_dict()``).

**A date is a** ``datetime.date`` **or its ISO spelling.** Every dated
argument takes either ``datetime.date(2026, 9, 25)`` or ``"2026-09-25"``, alone,
in a list or in a pair beside a value, and the two build the same thing. A
``datetime.datetime`` is taken for its date. Any other spelling is refused:
``"25/09/2026"`` raises ``ValueError`` quoting it. A tenor (``"5Y"``) is a
string too, and is never read as a date.

**A convention is its class member or its spelling.** Wherever a parameter
names one value of a closed set — a day count, a side, an interpolation
scheme, a leg — it takes the member (``hlx.dates.Frequency.SemiAnnual``) or
a string. A spelling is matched without regard to case or to ``_``, ``-``
and spaces, so ``"log_linear"``, ``"LogLinear"`` and ``"loglinear"`` are one
scheme, and the same vocabulary accepts the same spellings in every function
that takes it. A code an outside scheme punctuates — a day count such as
``"ACT/365.FIXED"`` — folds case only: ``"ACT/365"`` is not it. A spelling
outside the set raises ``ValueError`` naming the set; it is never read as
absent, false or a new name.

Every such class has one surface. ``Class.members()`` lists the members in
declaration order; ``Class.parse(spelling)`` and ``Class(spelling)`` build one;
``member.code()`` and ``str(member)`` give its canonical code, and
``repr(member)`` reads ``Class.Member``. A member is hashable, equals itself,
and is never equal to its spelling: compare a value read back with
``Direction.Pay``, not with ``"pay"``. A member that carries a value is built by
its own constructor (``Interpolation.tension_spline(2.0)``,
``RollConvention.day(15)``) and takes no separate keyword beside it.

A book, a market and an instrument copy (``copy.copy``, ``copy.deepcopy``)
and pickle, so a book and its market built here can be sent to a pool of
worker processes and valued there. What a pickle carries is the whole value:
a calibrated curve comes with the ladder it was solved from, one curve filed
under two roles is still one curve, and risk read in the worker is the risk
read here, to the bit. A market's data source is your own object, pickled
beside it as ``pickle`` pickles any object — so it has to be one ``pickle``
can save, a class defined at module level, say. The ``Records`` each worker
hands back pickle too. A pickle is read by the helixio version that wrote it;
another version refuses it, saying which wrote it. Within one process a copy
of the book per thread is enough, the valuations releasing the interpreter
lock.

Every result table comes back as a :class:`Records`, which converts itself:
``to_dict``, ``to_rows``, ``to_polars``, ``to_pandas`` and ``to_csv``. The two
dataframe readings import their library inside the method, so ``import helixio``
works without either and only a caller who asks for a dataframe pays for one.
"""

from helixio import (
    bonds,
    calibration,
    credit,
    curves,
    dates,
    fpml,
    fx,
    legs,
    linker,
    models,
    products,
    rates,
    qad,
    risk,
    templates,
    vols,
)
from helixio._core import (
    Book,
    BookCache,
    FinancingLifecycle,
    ExposureProfile,
    MarginAgreement,
    CollateralPath,
    CollateralAsset,
    CollateralBasket,
    WrongWayRisk,
    Calendar,
    Counterparty,
    CalibrationError,
    ConvergenceError,
    CurveError,
    HelixError,
    Index,
    Instrument,
    IntradayFixing,
    IntradayFixings,
    Leg,
    Lens,
    MarketContext,
    MarketDataError,
    MissingFixingError,
    MissingFxRateError,
    MissingMarketInputError,
    NoLadderError,
    Portfolio,
    PricingError,
    Records,
    RiskError,
    RiskFrame,
    RiskPool,
    Scenario,
    Selector,
    SolveError,
    Template,
    Trade,
    TradeLifecycle,
    Demand,
    MarketData,
    RecipeAsk,
    SecurityAnswer,
    SecurityAsk,
    SnapshotError,
    SourceError,
    __version__,
    data_source,
    set_data_source,
    MarketKind,
    IndexKind,
    ColumnKind,
)

__all__ = [
    "bonds",
    "calibration",
    "credit",
    "curves",
    "dates",
    "fpml",
    "fx",
    "legs",
    "linker",
    "models",
    "products",
    "rates",
    "qad",
    "risk",
    "templates",
    "vols",
    "Book",
    "BookCache",
    "FinancingLifecycle",
    "ExposureProfile",
    "MarginAgreement",
    "CollateralPath",
    "CollateralAsset",
    "CollateralBasket",
    "WrongWayRisk",
    "Counterparty",
    "Calendar",
    "CalibrationError",
    "ConvergenceError",
    "CurveError",
    "HelixError",
    "Index",
    "Instrument",
    "IntradayFixing",
    "IntradayFixings",
    "Leg",
    "Lens",
    "MarketContext",
    "MarketDataError",
    "MissingFixingError",
    "MissingFxRateError",
    "MissingMarketInputError",
    "NoLadderError",
    "Portfolio",
    "PricingError",
    "Records",
    "RiskError",
    "RiskFrame",
    "RiskPool",
    "Scenario",
    "Selector",
    "SolveError",
    "Template",
    "Trade",
    "TradeLifecycle",
    "Demand",
    "MarketData",
    "RecipeAsk",
    "SecurityAnswer",
    "SecurityAsk",
    "SnapshotError",
    "SourceError",
    "__version__",
    "data_source",
    "set_data_source",
    "MarketKind",
    "IndexKind",
    "ColumnKind",
]
