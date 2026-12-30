import datetime
from helixio._core import CryptoOption as _CryptoOption, ListedVolSurface as _ListedVolSurface
from helixio._stubs.intraday_fixings import IntradayFixings as _IntradayFixings

class SettlementWindow:
    """Spot averaging profile. Defaults to the 08:00 UTC Derive crypto expiry."""

    def __init__(self, *, expiry_hour: int = 8, minutes: int = 30) -> None: ...
    def value(
        self, option: _CryptoOption, at: datetime.datetime, spot: _IntradayFixings, *,
        max_age: datetime.timedelta, surface: _ListedVolSurface | None = None,
        official: _IntradayFixings | None = None,
    ) -> WindowValue:
        """Value per coin. Supply a surface before expiry and an official history to reconcile settlement."""

class WindowValue:
    """Venue and independent USD values per coin, with sticky-strike forward Greeks."""

    @property
    def index(self) -> str:
        """Reference index of the contract."""

    @property
    def elapsed_weight(self) -> float:
        """Observed fraction of the window."""

    @property
    def remaining_weight(self) -> float:
        """Unobserved fraction of the window."""

    @property
    def running_average(self) -> float | None:
        """Observed spot TWAP, absent until time has elapsed."""

    @property
    def venue_reference(self) -> float:
        """Blended index level."""

    @property
    def venue_mark(self) -> float:
        """Black premium on the blended level."""

    @property
    def fair_value(self) -> float:
        """Conditional average option premium."""

    @property
    def delta(self) -> float:
        """Change per unit forward move."""

    @property
    def gamma(self) -> float:
        """Delta change per unit forward move."""

    @property
    def vega(self) -> float:
        """Change per unit annual volatility."""

    @property
    def theta(self) -> float:
        """Change per day rolling new observations at the forward."""

    @property
    def official(self) -> float | None:
        """Published expiry index for ledger settlement."""

    @property
    def difference(self) -> float | None:
        """Official minus reconstructed index."""
