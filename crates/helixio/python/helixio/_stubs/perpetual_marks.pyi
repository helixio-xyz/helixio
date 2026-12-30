"""Impact prices from an order book, and perpetual marks rebuilt from
observations. Every book and price is the caller's; nothing reads a venue."""

import datetime

class BookLevel:
    """A price level of an order book: `price` per unit of the underlying in the
    quote asset, and `quantity` in contracts."""

    def __init__(self, price: float, quantity: float) -> None: ...
    @property
    def price(self) -> float:
        """The price per unit of the underlying, in the quote asset."""
    @property
    def quantity(self) -> float:
        """The size at the price, in contracts."""

class OrderBook:
    """An order book at one time, as the caller observed it. The sides may be
    given in any order. `time` needs a time zone."""

    def __init__(
        self,
        time: datetime.datetime,
        bids: list[BookLevel],
        asks: list[BookLevel],
    ) -> None: ...
    @property
    def time(self) -> datetime.datetime:
        """When the book was observed."""
    @property
    def bids(self) -> list[BookLevel]:
        """The bids, in the order given."""
    @property
    def asks(self) -> list[BookLevel]:
        """The asks, in the order given."""

class ImpactNotional:
    """The notional an impact price is averaged over, with its unit. `quote` is an
    amount of the quote asset, where each contract is `multiplier` units of the
    underlying, so a level is worth `price × quantity × multiplier` of quote.
    `contracts` is a size in contracts of the underlying."""

    @staticmethod
    def quote(amount: float, *, multiplier: float) -> ImpactNotional:
        """An amount of the quote asset, at `multiplier` units per contract."""
    @staticmethod
    def contracts(size: float) -> ImpactNotional:
        """A size in contracts of the underlying."""
    @property
    def amount(self) -> float:
        """The amount, in the quote asset or in contracts."""
    @property
    def unit(self) -> str:
        """`"quote"` or `"contracts"`."""
    @property
    def multiplier(self) -> float | None:
        """Units of the underlying per contract, for a quote notional; `None` for
        contracts."""

class ImpactPrices:
    """The impact bid and ask of one order book over one notional, in the quote
    asset per unit of the underlying."""

    @property
    def time(self) -> datetime.datetime:
        """When the book was observed."""
    @property
    def notional(self) -> ImpactNotional:
        """The notional averaged over."""
    @property
    def impact_bid(self) -> float:
        """The average price to sell the notional into the bids."""
    @property
    def impact_ask(self) -> float:
        """The average price to buy the notional from the asks."""

def impact_prices(book: OrderBook, notional: ImpactNotional) -> ImpactPrices:
    """The average prices to sell `notional` into the bids and buy it from the asks
    of `book`. A side that holds less than the notional is refused.

    Raises `ValueError` for a price, quantity, notional or multiplier that is not
    positive, a crossed book, or a side short of the notional, naming the side,
    what it holds and what was asked."""

class MarkProfile:
    """How a perpetual's mark is rebuilt: spot plus the time-weighted average of
    perp less spot over `window`, held within `lower_ratio` to `upper_ratio` of
    spot. `perp_price` names the perp price the observations hold, as the caller
    states it; it is reported back and never interpreted. With `max_gap` set, an
    observation that stood longer than that before the next one, or the mark time,
    refuses the mark."""

    def __init__(
        self,
        *,
        perp_price: str,
        window: datetime.timedelta,
        lower_ratio: float,
        upper_ratio: float,
        max_gap: datetime.timedelta | None = None,
    ) -> None: ...
    @property
    def perp_price(self) -> str:
        """The perp price the observations hold, as the caller named it."""
    @property
    def window(self) -> datetime.timedelta:
        """The length of the window the premium is averaged over."""
    @property
    def lower_ratio(self) -> float:
        """The lowest mark, as a fraction of spot."""
    @property
    def upper_ratio(self) -> float:
        """The highest mark, as a fraction of spot."""
    @property
    def max_gap(self) -> datetime.timedelta | None:
        """The longest an observation may stand before the next one, or the mark
        time; `None` takes the observations as they are."""

class MarkObservation:
    """A perp and spot price observed together at `time`. Each observation holds
    until the next one. `time` needs a time zone."""

    def __init__(self, time: datetime.datetime, perp: float, spot: float) -> None: ...
    @property
    def time(self) -> datetime.datetime:
        """When they were observed."""
    @property
    def perp(self) -> float:
        """The perpetual's price, of the kind the profile names."""
    @property
    def spot(self) -> float:
        """The underlying's spot price."""

class ReconstructedMark:
    """A mark rebuilt at `time`. `clamp` is `"lower"` or `"upper"` where the mark
    was held at a band edge, and `None` otherwise."""

    @property
    def time(self) -> datetime.datetime:
        """The time the mark is for."""
    @property
    def spot(self) -> float:
        """The spot price in force at that time."""
    @property
    def premium(self) -> float:
        """The time-weighted average of perp less spot over the window."""
    @property
    def unclamped(self) -> float:
        """Spot plus the premium, before the band is applied."""
    @property
    def mark(self) -> float:
        """The mark, within the band."""
    @property
    def clamp(self) -> str | None:
        """`"lower"` or `"upper"` where the mark was held at a band edge, else `None`."""

class MarkComparison:
    """A reference mark and the mark rebuilt at its time. Where no mark can be
    rebuilt, `mark` is `None` and `reason` says why."""

    @property
    def time(self) -> datetime.datetime:
        """The reference's time."""
    @property
    def reference(self) -> float:
        """The reference mark."""
    @property
    def mark(self) -> ReconstructedMark | None:
        """The rebuilt mark, or `None` where none could be built."""
    @property
    def difference(self) -> float | None:
        """The rebuilt mark less the reference, or `None` where no mark was built."""
    @property
    def reason(self) -> str | None:
        """Why no mark could be built, or `None`."""

def reconstruct_mark(
    observations: list[MarkObservation],
    at: datetime.datetime,
    profile: MarkProfile,
) -> ReconstructedMark:
    """The mark at `at`, from the observations in force over its window.

    Raises `ValueError` for an invalid profile or observation, duplicate
    observation times, no observation in force at `at`, none in force at the
    window's start, or an observation standing longer than the profile's `max_gap`."""

def reconcile_marks(
    observations: list[MarkObservation],
    profile: MarkProfile,
    reference: list[tuple[datetime.datetime, float]],
) -> list[MarkComparison]:
    """Compares the marks rebuilt at each reference time with the reference mark
    there, one row per reference time.

    Raises `ValueError` for an invalid profile, observation or reference mark, or
    duplicate observation times. A reference time with no rebuildable mark gets a
    row with its reason instead."""
