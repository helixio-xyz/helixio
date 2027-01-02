"""Stubs of raw option quotes, and the chain and forward read from them."""

import datetime

from helixio._core import OptionChain, OptionKind, Records

class QuoteWeighting:
    """What makes one option quote count more than another in a fit: nothing
    (``Equal``), a tighter bid-ask ``Spread``, or more ``Volume``."""

    Equal: QuoteWeighting
    Spread: QuoteWeighting
    Volume: QuoteWeighting

    def __init__(self, spelling: str) -> None: ...
    def __str__(self) -> str: ...
    def code(self) -> str:
        """The core's canonical code — the string the parser would take."""
    @staticmethod
    def members() -> list["QuoteWeighting"]:
        """Every member, in the core's declaration order."""
    @staticmethod
    def parse(spelling: str) -> "QuoteWeighting":
        """The member a spelling names — any string the core's parser takes —
        or `ValueError` listing the accepted spellings."""

class ImpliedForward:
    """A forward price read from calls and puts at the same strikes."""

    @property
    def forward(self) -> float:
        """The forward price."""
    @property
    def low(self) -> float:
        """The least forward among the strikes read."""
    @property
    def high(self) -> float:
        """The greatest forward among the strikes read."""
    @property
    def strikes(self) -> int:
        """How many strikes were read."""

class PreparedOptionChain:
    """A chain ready for `calibrate_listed_vols`, from `prepare_option_chain`."""

    @property
    def chain(self) -> OptionChain:
        """The quotes kept, as premiums with weights."""
    @property
    def implied_forward(self) -> ImpliedForward | None:
        """How the forward was inferred, or `None` where it was given."""
    def rejected_records(self) -> Records:
        """One row per quote set aside, and the reason. `value` is the price read,
        or `nan` before there was one."""

def implied_forward(
    strikes: list[float],
    calls: list[float],
    puts: list[float],
    *,
    discount: float = 1.0,
    max_strikes: int = 7,
) -> ImpliedForward:
    """The forward price that calls and puts at the same strikes imply.

    `strikes`, `calls` and `puts` are columns of one length, with premiums per
    unit of the underlying, and `discount` is the factor to the payment. It reads
    up to `max_strikes` strikes, those nearest the money, and answers their
    median."""

def prepare_option_chain(
    expiry: datetime.datetime,
    time: datetime.datetime,
    *,
    strikes: list[float],
    kinds: list[OptionKind | str],
    bids: list[float | None] | None = None,
    asks: list[float | None] | None = None,
    lasts: list[float | None] | None = None,
    volumes: list[float | None] | None = None,
    times: list[datetime.datetime | None] | None = None,
    forward: float | None = None,
    discount: float = 1.0,
    weighting: QuoteWeighting | str = "spread",
    prefer_last: bool = False,
    max_age: datetime.timedelta | None = None,
    max_relative_spread: float | None = None,
    min_volume: float | None = None,
    forward_strikes: int = 7,
) -> PreparedOptionChain:
    """One expiry's chain for `calibrate_listed_vols`, from the quotes a venue
    published at `time`.

    The quotes are columns, one value per option, so the columns of a DataFrame
    go in as they are. `strikes` and `kinds` (`call` or `put`) are required, with
    `bids` and `asks`, or `lasts`, or all three, in premium per unit of the
    underlying. A missing number is `None` or `nan`. `times` says when each price
    was last updated. Every time needs a time zone.

    The price is the middle of the bid and ask, and the last traded price where
    the venue states neither or `prefer_last` is set. `max_age`,
    `max_relative_spread` (a fraction of the mid) and `min_volume` set quotes
    aside. Where the venue quotes calls and puts, those in the money are set aside
    too. `weighting` says what makes a quote count more.

    With no `forward`, calls and puts at the same strikes imply it, from the
    `forward_strikes` strikes nearest the money. `discount` is the factor from
    `time` to the payment. The early-exercise premium of an American option is not
    removed."""
