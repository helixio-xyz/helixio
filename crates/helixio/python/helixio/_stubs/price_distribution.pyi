"""Stubs of the price distribution a listed volatility surface implies."""

import datetime

from helixio._core import Records

class PriceDistribution:
    """One expiry's distribution of the underlying's price, from
    `ListedVolSurface.distribution`.

    These are the probabilities option prices imply, under the forward measure.
    They carry a risk premium and are not a forecast. A smile with butterfly
    arbitrage has a negative density somewhere, which `negative_probability`
    measures; `calibrate_listed_vols(..., butterfly_free=True)` fits one without."""

    @property
    def expiry(self) -> datetime.datetime:
        """The instant the price is observed, in UTC."""
    @property
    def forward(self) -> float:
        """The forward price, which is also the mean."""
    def density(self, price: float) -> float:
        """The probability density at `price`, per unit of price."""
    def probability_below(self, price: float) -> float:
        """The probability that the price ends below `price`."""
    def probability_above(self, price: float) -> float:
        """The probability that the price ends above `price`, accurate where it is
        too small to be one less `probability_below`."""
    def probability_between(self, low: float, high: float) -> float:
        """The probability that the price ends between `low` and `high`."""
    def quantile(self, probability: float) -> float:
        """The price with `probability`, a decimal between 0 and 1, of ending below
        it."""
    def moments(self) -> PriceMoments:
        """The mean, variance, skewness and excess kurtosis of the price, over the
        whole distribution. A fitted call wing often makes some infinite."""
    def moments_between(self, low: float, high: float) -> PriceMoments:
        """The moments of the price given that it ends between `low` and `high`. They
        are finite where `moments` are not, and say nothing of the tails left out."""
    def negative_probability(self) -> float:
        """How much probability the smile makes negative, as a positive number:
        zero on a smile with no butterfly arbitrage within ten standard
        deviations."""
    def prices(self, points: int = 201, *, tail: float = 0.001) -> list[float]:
        """`points` evenly spaced prices that leave `tail` probability out on each
        side."""
    def records(self, prices: list[float] | None = None) -> Records:
        """One row per price: `price`, `density`, `probability_below` and
        `probability_above`. With no `prices`, those `prices()` gives."""

class PriceMoments:
    """The mean and standardised moments of a price, from
    `PriceDistribution.moments` or `moments_between`.

    A steep call wing makes the higher moments infinite. They read as `inf` then,
    and a ratio with an infinite variance as `nan`."""

    @property
    def mean(self) -> float:
        """The expected price: the forward, over the whole distribution."""
    @property
    def variance(self) -> float:
        """The variance, in squared price units."""
    @property
    def skewness(self) -> float:
        """The third central moment over the standard deviation cubed."""
    @property
    def excess_kurtosis(self) -> float:
        """The fourth central moment over the variance squared, less three."""
