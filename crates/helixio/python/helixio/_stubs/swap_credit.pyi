"""Stubs of the standalone swap CVA and DVA report."""

import datetime

from helixio._core import Instrument, MarginAgreement, MarketContext, Records

class SwapCreditAdjustments:
    """Clean and credit-adjusted value of one standalone, uncollateralised swap,
    from `swap_credit_adjustments`. Amounts are present values in `currency`,
    signed for `reporting_party`; `cva` is a positive cost and `dva` a positive
    benefit, so `adjusted_npv` is `clean_npv - cva + dva`."""

    @property
    def as_of(self) -> datetime.date:
        """The valuation date."""
    @property
    def reporting_party(self) -> str:
        """Whose books the values are signed for, by its credit curve."""
    @property
    def counterparty(self) -> str:
        """The other party, by its credit curve."""
    @property
    def own_recovery(self) -> float:
        """The recovery applied on the reporting party's default."""
    @property
    def counterparty_recovery(self) -> float:
        """The recovery applied on the counterparty's default."""
    @property
    def currency(self) -> str:
        """The currency of every amount."""
    @property
    def discount_curve(self) -> str:
        """The key of the discount curve, as the market lists it."""
    @property
    def fixed_rate(self) -> float:
        """The contractual fixed rate, the strike of every swaption."""
    @property
    def default_convention(self) -> str:
        """When default is observed and where each exposure is measured."""
    @property
    def limitations(self) -> list[str]:
        """What the approximation leaves out, one statement each."""
    @property
    def clean_npv(self) -> float:
        """The swap's value without default, as a book reports it."""
    @property
    def cva(self) -> float:
        """Expected loss on the counterparty's default, a positive cost."""
    @property
    def dva(self) -> float:
        """Expected benefit on own default, a positive amount."""
    @property
    def adjusted_npv(self) -> float:
        """Clean value less CVA plus DVA."""
    def records(self) -> Records:
        """One row per default interval: `start` and `end`, the discounted
        `positive_exposure` and `negative_exposure` at its start, the
        probabilities `counterparty_default` and `own_default` that each party
        defaults in it first, and its `cva` and `dva`. Empty once matured."""

def swap_credit_adjustments(
    swap: Instrument,
    market: MarketContext,
    *,
    reporting_party: str,
    counterparty: str,
    margin: MarginAgreement | None,
    netted_with: list[Instrument],
    own_recovery: float | None = None,
    counterparty_recovery: float | None = None,
) -> SwapCreditAdjustments:
    """CVA, DVA and credit-adjusted value of one swap, beside its clean value.

    For a single-currency fixed-for-floating swap that is uncollateralised and
    closed out on its own. At each fixed-leg boundary the exposure is a payer
    or receiver swaption on the coupons left, struck at the contractual rate;
    until the first boundary it is today's clean value. The first party to
    default closes the trade. Simultaneous default is ignored, and default is
    independent of rates. The result's `limitations` list the rest.

    `reporting_party` and `counterparty` name credit curves the market holds,
    such as `"ACME/SeniorUnSec/XR14/USD"`. A recovery left out is the one pinned
    with its curve. `margin` and `netted_with` have no default, because a swap
    cannot say whether it is secured or netted: pass `None` and `[]`. The clean
    value of the swap and of any book is unchanged.

    Raises:

    `ValueError` for a margin agreement, for trades to net with, for a swap
    discounting under another currency's CSA, and for a schedule or product the
    approximation does not cover, naming the reason.
    `MissingMarketInputError` naming the curve, recovery, fixing or swaption
    volatility the market lacks.
    """
