"""Stubs of liquidation boundaries and partial closeouts."""

import datetime

from helixio._core import (
    CloseoutAssumption,
    MarginAccount,
    Records,
    RiskUniverse,
    StandardMarginAccount,
)

class ShockRange:
    """The relative moves of one factor to search, from `low`, zero or negative, to
    `high`, zero or positive, in equal `steps` from 1 to 200. Zero is always
    searched too.
    """

    def __init__(self, low: float, high: float, *, steps: int = 10) -> None: ...

class LiquidationBoundary:
    """Where an account's maintenance margin is breached, from
    `liquidation_boundary`.
    """

    @property
    def maintenance_margin(self) -> float:
        """Maintenance margin before any move."""
    @property
    def reasons(self) -> list[str]:
        """Why there is no single threshold: `already_breached`, `several_factors`,
        `several_crossings` or `no_breach`. Empty where there is one.
        """
    def threshold(self) -> tuple[str, float] | None:
        """The one factor that moves the margin, `spot`, `vol` or `collateral`, and
        the relative move at which it is breached. `None` where one number would
        mislead.
        """
    def explanation(self) -> str:
        """The threshold in words, or why there is none."""
    def records(self) -> Records:
        """Every change of coverage along one factor, with the other two unchanged.
        `shock` is the last move that leaves the account covered. Moving further
        from zero, a `breach` is entered or a `recovery` leaves one.
        """
    def factor_records(self) -> Records:
        """One row per factor. `matters` is one where it moves the margin anywhere
        on the surface, `monotone` one where the margin only rises or only falls
        with the other two unchanged, and `crossings` counts the changes of
        coverage then.
        """
    def surface_records(self) -> Records:
        """The breach surface: one row per change of coverage along spot, at each
        move of volatility and collateral. `maintenance_margin` is with spot
        unchanged. Where coverage never changes there is one row, with
        `spot_shock` `nan` and `crossing` blank.
        """

class PartialClose:
    """Part of one option or perpetual to close: the underlying of its market or
    bucket, the label it carries there, and the fraction closed, above zero and
    at most one.
    """

    def __init__(self, underlying: str, label: str, fraction: float) -> None: ...

class PartialCloseout:
    """An account before and after a partial closeout, from `partial_closeout`."""

    @property
    def margin_before(self) -> float:
        """Maintenance margin before."""
    @property
    def margin_after(self) -> float:
        """Maintenance margin of what is left."""
    @property
    def value_before(self) -> float:
        """The value of the account before."""
    @property
    def value_after(self) -> float:
        """Its value after, lower by the slippage and fees."""
    @property
    def residual(self) -> StandardMarginAccount | MarginAccount:
        """What is left, as the class of account that was passed."""
    def cost(self) -> float:
        """Slippage and fees together, zero or negative."""
    def requirement_released(self) -> float:
        """The fall in the maintenance requirement, negative where closing raised
        it. The margin moves by this and `cost()` together.
        """
    def outcome(self) -> str:
        """`restored` where the account was breached and is now covered,
        `still_covered`, `still_breached`, or `worsened` where it is breached by
        more than before.
        """
    def explanation(self) -> str:
        """The outcome in words, with what the close released and cost."""
    def records(self) -> Records:
        """One row per position closed. `quantity` has the sign of the position and
        `proceeds` is cash received at the mark. `slippage` and `fee` are zero or
        negative.
        """

def shock_margin_account[AccountT: (StandardMarginAccount, MarginAccount)](
    account: AccountT,
    *,
    spot: float = 0.0,
    vol: float = 0.0,
    collateral: float = 0.0,
    underlying: str | None = None,
    tracking: list[str] | None = None,
) -> AccountT:
    """`account`, of either class, at the prices and volatilities after a joint
    relative move, with the P&L of its perpetuals left unsettled.

    `spot` moves spot, forwards, perpetual prices and the collateral that tracks
    it, `vol` every volatility, and `collateral` every collateral price on top.
    Spot and volatility move for `underlying`, or for all of them together
    without it. Collateral in a moved bucket, named after a moved underlying or
    listed in `tracking` moves with spot. Open orders keep their limit prices.

    Raises `ValueError` for a move of -1 or below, other than one of -1 in
    volatility, or a name the account does not hold.
    """

def liquidation_boundary(
    account: StandardMarginAccount | MarginAccount,
    *,
    spot: ShockRange,
    vol: ShockRange,
    collateral: ShockRange,
    as_of: datetime.datetime,
    universes: list[RiskUniverse] | None = None,
    underlying: str | None = None,
    tracking: list[str] | None = None,
) -> LiquidationBoundary:
    """Where the maintenance margin of `account` is breached as spot, volatility and
    collateral move, at `as_of`, a time with a time zone.

    A `StandardMarginAccount` is margined by `standard_margin` and needs its
    `universes`; a `MarginAccount` is margined by `portfolio_margin`. The margin
    is worked out again in full at every move. `spot`, `vol` and `collateral` are
    the ranges searched, and `underlying` and `tracking` say what moves, as in
    `shock_margin_account`. Open orders are not read.

    The result has a single threshold only where one factor alone moves the
    margin and the breach is crossed once. Otherwise read `surface_records()`.
    A breach narrower than a step can be missed away from strikes.

    Raises `ValueError` for an account that cannot be margined, a name it does
    not hold, and a range that does not hold zero, reaches -1 (below -1 for
    `vol`) or has no steps or more than 200.
    """

def partial_closeout(
    account: StandardMarginAccount | MarginAccount,
    closes: list[PartialClose],
    *,
    assumptions: list[CloseoutAssumption],
    as_of: datetime.datetime,
    perpetual_fee: float = 0.0,
    option_fee: float = 0.0,
    universes: list[RiskUniverse] | None = None,
) -> PartialCloseout:
    """Closes part of the positions named at the prices in `account`, takes slippage
    and fees from cash, and margins what is left at `as_of`.

    An option is closed at its value and a perpetual at its mark price, whose
    unsettled P&L is paid in the same proportion. Slippage is that of
    `closeout_cost` for the part closed, under one of `assumptions` per
    underlying. The fees are decimals of the size closed at spot. A
    `StandardMarginAccount` needs its `universes`. To close out after a move,
    pass the account `shock_margin_account` gives. Collateral is not sold.

    Raises `ValueError` for an account that cannot be margined, a label that is
    not exactly one option or perpetual of its underlying, a position closed
    twice, a fraction outside zero to one, a negative fee, and an underlying
    closed with no assumption.
    """
