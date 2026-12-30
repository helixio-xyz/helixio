"""Stubs of the margin of a subaccount and what explains it."""

import datetime

from helixio._core import (
    AccountMarginRules,
    CloseoutAssumption,
    CollateralBalance,
    CollateralRule,
    MarginAccount,
    PortfolioMargin,
    Records,
    RiskUniverse,
    StandardMargin,
    StandardMarginAccount,
    StandardMarket,
    UnderlyingMarginRules,
)
from helixio._stubs.liquidation import (
    LiquidationBoundary,
    PartialClose,
    PartialCloseout,
    ShockRange,
)

class PortfolioMarketRules:
    """The portfolio margin rules of one underlying."""

    def __init__(self, underlying: str, rules: UnderlyingMarginRules) -> None: ...

class PortfolioCollateralRule:
    """An asset that counts as collateral under portfolio margin, with the haircuts
    of `rule`. It offsets the positions on the underlying it `tracks` and takes
    their shocks. Without one it takes its haircut only.
    """

    def __init__(self, rule: CollateralRule, *, tracks: str | None = None) -> None: ...

class PortfolioManagerRules:
    """The rules of a manager that margins by portfolio. `manager` is its id, which
    a universe lists with no standard rules.
    """

    def __init__(
        self,
        manager: str,
        *,
        markets: list[PortfolioMarketRules],
        contingency: AccountMarginRules,
        collateral: list[PortfolioCollateralRule] | None = None,
    ) -> None: ...

class MarginRulebook:
    """Every universe and rule that applies from `effective`, a time with a time
    zone, until a later rulebook does. `portfolio` has the rules of the managers
    that margin by portfolio.
    """

    def __init__(
        self,
        effective: datetime.datetime,
        *,
        universes: list[RiskUniverse],
        portfolio: list[PortfolioManagerRules] | None = None,
    ) -> None: ...

class ManagerAssignment:
    """The manager of a subaccount from `effective`, a time with a time zone, until
    a later assignment of the same subaccount.
    """

    def __init__(self, subaccount: str, manager: str, effective: datetime.datetime) -> None: ...

class Subaccount:
    """What a subaccount holds, whichever way it is margined. `cash` is the balance
    of the cash asset, negative when borrowed, and `cash_price` its price, one at
    its peg. Portfolio margin takes no open orders.
    """

    def __init__(
        self,
        id: str,
        *,
        cash: float = 0.0,
        cash_price: float = 1.0,
        collateral: list[CollateralBalance] | None = None,
        markets: list[StandardMarket] | None = None,
    ) -> None: ...

class EffectiveManager:
    """The manager in force for a subaccount, from `resolve_subaccount_manager`."""

    @property
    def manager(self) -> str:
        """Its id."""
    @property
    def universe(self) -> RiskUniverse:
        """The universe it belongs to."""
    @property
    def assigned(self) -> datetime.datetime:
        """When it became the subaccount's."""
    @property
    def rules_effective(self) -> datetime.datetime:
        """When its rules took effect."""
    @property
    def portfolio(self) -> PortfolioManagerRules | None:
        """Its rules where it margins by portfolio. `None` where it margins by the
        standard rules in `universe`.
        """
    def method(self) -> str:
        """How it margins, `standard` or `portfolio`."""

class AccountMargin:
    """The margin of a subaccount at one time, from `account_margin`. Both margin
    figures are what is left after a requirement, so they are positive while it
    is covered.
    """

    @property
    def subaccount(self) -> Subaccount:
        """The subaccount as given."""
    @property
    def as_of(self) -> datetime.datetime:
        """The time it is margined at."""
    @property
    def manager(self) -> EffectiveManager:
        """The manager in force then."""
    @property
    def account(self) -> StandardMarginAccount | MarginAccount:
        """The account as its method reads it, a `StandardMarginAccount` or a
        `MarginAccount`.
        """
    @property
    def detail(self) -> StandardMargin | PortfolioMargin:
        """The result of that method, a `StandardMargin` or a `PortfolioMargin`."""
    def method(self) -> str:
        """How it was margined, `standard` or `portfolio`."""
    def settlement(self) -> str:
        """The asset every amount is in."""
    def mark_to_market(self) -> float:
        """The value of the account before any requirement."""
    def initial_margin(self) -> float:
        """What is left after the initial requirement, before open orders."""
    def maintenance_margin(self) -> float:
        """What is left after the maintenance requirement."""
    def available_funds(self) -> float:
        """Initial margin after open orders. New risk needs it to be positive."""
    def breached(self) -> bool:
        """Whether the maintenance requirement is not met."""
    def liquidation_boundary(
        self,
        *,
        spot: ShockRange,
        vol: ShockRange,
        collateral: ShockRange,
        underlying: str | None = None,
        tracking: list[str] | None = None,
    ) -> LiquidationBoundary:
        """Where the maintenance requirement is breached as spot, volatility and
        collateral move over the ranges given, as in `risk.liquidation_boundary`.
        """
    def partial_closeout(
        self,
        closes: list[PartialClose],
        *,
        assumptions: list[CloseoutAssumption],
        perpetual_fee: float = 0.0,
        option_fee: float = 0.0,
    ) -> PartialCloseout:
        """The account after part of it is closed, net of slippage and fees, as in
        `risk.partial_closeout`.
        """
    def stress(
        self,
        *,
        spot: float = 0.0,
        vol: float = 0.0,
        collateral: float = 0.0,
        confidence: float | None = None,
        assumptions: list[CloseoutAssumption] | None = None,
        perpetual_fee: float = 0.0,
        option_fee: float = 0.0,
        underlying: str | None = None,
        tracking: list[str] | None = None,
    ) -> StressedAccountMargin:
        """What each move does to the margin on its own, and what they do only
        together. Each is margined again in full.

        `spot`, `vol`, `collateral`, `underlying` and `tracking` are as in
        `shock_margin_account`. `confidence`, zero to one, caps the confidence of
        every feed, which adds to the initial requirement only. With `assumptions`,
        one per underlying held, the cost of closing every option and perpetual is
        taken from the margin, fees included. Neither method requires that cost.

        Raises `ValueError` for a move or name `shock_margin_account` refuses, a
        confidence outside zero to one, and a closeout `partial_closeout` refuses.
        """
    def records(self) -> Records:
        """The addends, one row each, with `underlying` blank for the whole account.
        `initial` and `maintenance` sum to the two margin figures, and over the
        rows whose `kind` is `value` to the account's value.
        """

class StressedAccountMargin:
    """The margin of an account before and after a stress, from
    `AccountMargin.stress`.
    """

    @property
    def initial_before(self) -> float:
        """Initial margin before."""
    @property
    def maintenance_before(self) -> float:
        """Maintenance margin before."""
    def initial_after(self) -> float:
        """Initial margin after every move together."""
    def maintenance_after(self) -> float:
        """Maintenance margin after every move together."""
    def records(self) -> Records:
        """The change each move makes on its own: `spot`, `vol`, `collateral`,
        `oracle_confidence` and `liquidity`. `interaction` is what they do only
        together, so the rows sum to the whole change.
        """

class SnapshotFigure:
    """One figure of a `MarginSnapshot`, as an addend to margin: negative for a
    charge. `item` is a name `AccountMargin.records` gives, or any other, which is
    then compared with zero. Leave `underlying` out for the whole account and
    `position` out for all of the item's together.
    """

    def __init__(
        self,
        item: str,
        *,
        initial: float,
        maintenance: float,
        underlying: str | None = None,
        position: str | None = None,
    ) -> None: ...

class MarginSnapshot:
    """A subaccount's margin as stated elsewhere at `as_of`, a time with a time zone.
    Both margins are positive while it is covered, and the initial one is before
    open orders. `figures` is what it itemises, which can be nothing.
    """

    def __init__(
        self,
        subaccount: str,
        *,
        as_of: datetime.datetime,
        settlement: str,
        initial_margin: float,
        maintenance_margin: float,
        figures: list[SnapshotFigure] | None = None,
    ) -> None: ...

class MarginComparison:
    """Why two margins differ, item by item, from `compare_margins` or
    `compare_to_snapshot`.
    """

    @property
    def base_name(self) -> str:
        """What the base is."""
    @property
    def other_name(self) -> str:
        """What the other is."""
    def initial_change(self) -> float:
        """The initial margin of the other less that of the base."""
    def maintenance_change(self) -> float:
        """The maintenance margin of the other less that of the base."""
    def explanation(self) -> str:
        """The difference in maintenance margin in words: the two figures, whether
        each is breached, and the items that make the most of it.
        """
    def records(self) -> Records:
        """One row per item and position. `initial` and `maintenance` are the other
        less the base, and sum to the differences between the margins.
        """
    def item_records(self) -> Records:
        """`records()` with the positions of each item summed."""

def resolve_subaccount_manager(
    subaccount: str,
    assignments: list[ManagerAssignment],
    rulebooks: list[MarginRulebook],
    *,
    as_of: datetime.datetime,
) -> EffectiveManager:
    """The manager in force for `subaccount` at `as_of`, a time with a time zone,
    with its universe and rules: the latest of `assignments` and `rulebooks` to
    have taken effect.

    Raises `ValueError` where neither has, two take effect at the same time, the
    rulebook does not have the manager in exactly one universe, or the manager
    does not have either standard or portfolio rules.
    """

def account_margin(
    subaccount: Subaccount,
    assignments: list[ManagerAssignment],
    rulebooks: list[MarginRulebook],
    *,
    as_of: datetime.datetime,
) -> AccountMargin:
    """The margin of `subaccount` at `as_of`, a time with a time zone, by the method
    and rules of the manager in force for it then.

    `standard_margin` and `portfolio_margin` stay separate: the manager settles
    which one applies. The result reports either in the same rows.

    Raises `ValueError` as `resolve_subaccount_manager` and the method do. Under
    portfolio margin it is also raised for an open order, a market or borrowed
    asset the manager does not list, and collateral that tracks an underlying the
    account has no market for.
    """

def compare_margins(base: AccountMargin, other: AccountMargin) -> MarginComparison:
    """Why the margin of `other` differs from that of `base`, position by position.
    They can be two accounts, or one under two managers or at two times.

    Items are matched by market, name and position, so give a position the same
    label in both accounts to set it against itself. Raises `ValueError` where
    they are not in one cash asset.
    """

def compare_to_snapshot(margin: AccountMargin, snapshot: MarginSnapshot) -> MarginComparison:
    """Why `margin` differs from `snapshot`, which is the base, item by item.

    An item is as fine as the snapshot gives it. All it does not itemise, on
    either side, is in one `not_itemised` row. Raises `ValueError` where they are
    not of one subaccount, time and cash asset, for a figure that is not finite,
    and for two that overlap.
    """
