"""Risk measures, P&L prediction, attribution and reconciliation.

The measures a desk names — ``DV01``, ``PAR_LADDER``, ``CS01``, ``INF01`` — are
filed by asset class: ``risk.rates``, ``risk.credit``, ``risk.fx``,
``risk.inflation`` and ``risk.equity``, with ``risk.NPV`` beside them.
``risk.catalogue()`` lists every one; ``Book.available_measures`` lists the
ones a book can answer. Any other point of the grammar is a
``risk.Measure``, built with ``risk.delta`` from typed
parts — ``Axis``, ``Basis``, ``Aggregation`` and ``Scale``. A credit bump's
kind is a ``Sensitivity``. Every one of these classes lists its members with
``members()`` and builds one from a spelling with ``parse()``.

``explain_pnl``, ``predicted_pnl`` and ``reset_pnl`` here read between two
**markets** a caller holds and do no IO. The methods of the same names on
``Book`` read between two **dates** of the market the book carries, fetching
what either lacks; across days ``Book.explain_pnl`` also opens with cash and
carry. They are two readings, not one under two paths.

``explain_intraday_pnl`` reads between two **UTC times** instead, for
perpetual, spot and option positions that change in between, from marks, fills,
transfers, funding and settlements the caller supplies. ``accrue_funding`` and
``periodic_funding`` work out that funding from rates or an index, and
``PerpetualLedger`` replays a perpetual's events into its cash and prices.
``value_perpetual`` reads a ledger at each kind of price, ``attribute_perpetual``
splits what a trade earned between two of its ledgers, and
``reconcile_subaccount`` compares the trades with a venue's statement.
``replay_delta_hedge`` runs such ledgers beside a ``products.OptionPackage``
through expiry, and splits the P&L of the two by cause.

``portfolio_margin`` gives the initial and maintenance margin of a
``MarginAccount`` of options, perpetuals and collateral under rules the caller
states. ``stress_margin_account`` and ``closeout_cost`` are stresses of the
caller's own beside it, and are no part of the margin.

``standard_margin`` charges each position on its own under the rules of the
account's ``MarginManager`` in its ``RiskUniverse``. It reserves for open orders
and gives the funds, leverage and perpetual sizes left.

``liquidation_boundary`` finds where either margin's maintenance figure is
breached as spot, volatility and collateral move: one threshold where that means
something, and a surface where it does not. ``partial_closeout`` closes part of
the positions with slippage and fees and says whether coverage is restored.

``swap_credit_adjustments`` gives the CVA and DVA of one uncollateralised swap,
from swaptions on what is left of it at each fixed-leg boundary.

Re-exports from the native extension and defines nothing: a behaviour defined
here would be a behaviour with no Rust twin.
"""

from helixio._core import (
    Sensitivity,
    NPV,
    Aggregation,
    Axis,
    Basis,
    CarryRollReport,
    ExplainReport,
    FeePayment,
    FundingAccrual,
    FundingIndex,
    FundingPayment,
    FundingPolicy,
    FundingRate,
    accrue_funding,
    funding_premium,
    periodic_funding,
    IntradayPnl,
    LedgerEvent,
    MarkPrice,
    ListedOptionGreeks,
    OptionMarket,
    WindowValue,
    SettlementWindow,
    CryptoOptionLedger,
    PerpetualLedger,
    PerpetualPrices,
    PerpetualValuation,
    StatementLine,
    SubaccountReconciliation,
    SubaccountStatement,
    TradeAttribution,
    attribute_perpetual,
    reconcile_subaccount,
    value_perpetual,
    OptionSettlement,
    PositionActivity,
    PositionFill,
    PositionTransfer,
    explain_intraday_pnl,
    DeltaHedgeReport,
    HedgeAttribution,
    HedgePnl,
    LegExecution,
    LegObservation,
    PackageObservation,
    PerpetualHedge,
    replay_delta_hedge,
    MarginVolShock,
    MarginRate,
    MarginScenario,
    VolShockRules,
    SkewRules,
    ForwardRules,
    OptionDiscountRules,
    UnderlyingMarginRules,
    AccountMarginRules,
    MarginOption,
    MarginPerpetual,
    MarginCollateral,
    MarginBucket,
    MarginAccount,
    PortfolioMargin,
    UnderlyingStress,
    CloseoutAssumption,
    MarginStress,
    portfolio_margin,
    stress_margin_account,
    closeout_cost,
    ShortOptionRules,
    StandardMarketRules,
    CollateralRule,
    StandardMarginRules,
    MarginManager,
    RiskUniverse,
    CollateralBalance,
    OpenOrder,
    StandardMarket,
    StandardMarginAccount,
    StandardMargin,
    resolve_margin_manager,
    standard_margin,
    Measure,
    PortfolioExplain,
    PredictedPnl,
    Preset,
    Reconciliation,
    ResetPnl,
    Scale,
    Scales,
    ShiftType,
    catalogue,
    default_order,
    delta,
    explain_pnl,
    predicted_pnl,
    reconcile,
    reset_pnl,
    Dimension,
    QuantityKind,
    AssetClass,
    CarryRollLeg,
    ShockRange,
    LiquidationBoundary,
    PartialClose,
    PartialCloseout,
    shock_margin_account,
    liquidation_boundary,
    partial_closeout,
    SwapCreditAdjustments,
    swap_credit_adjustments,
)
from helixio._core import credit_measures as credit
from helixio._core import equity_measures as equity
from helixio._core import fx_measures as fx
from helixio._core import inflation_measures as inflation
from helixio._core import rates_measures as rates

__all__ = [
    "Sensitivity",
    "NPV",
    "Aggregation",
    "Axis",
    "Basis",
    "CarryRollReport",
    "ExplainReport",
    "FeePayment",
    "FundingAccrual",
    "FundingIndex",
    "FundingPayment",
    "FundingPolicy",
    "FundingRate",
    "accrue_funding",
    "funding_premium",
    "periodic_funding",
    "IntradayPnl",
    "LedgerEvent",
    "MarkPrice",
    "ListedOptionGreeks",
    "OptionMarket",
    "WindowValue",
    "SettlementWindow",
    "CryptoOptionLedger",
    "PerpetualLedger",
    "PerpetualPrices",
    "PerpetualValuation",
    "StatementLine",
    "SubaccountReconciliation",
    "SubaccountStatement",
    "TradeAttribution",
    "attribute_perpetual",
    "reconcile_subaccount",
    "value_perpetual",
    "OptionSettlement",
    "PositionActivity",
    "PositionFill",
    "PositionTransfer",
    "explain_intraday_pnl",
    "DeltaHedgeReport",
    "HedgeAttribution",
    "HedgePnl",
    "LegExecution",
    "LegObservation",
    "PackageObservation",
    "PerpetualHedge",
    "replay_delta_hedge",
    "MarginVolShock",
    "MarginRate",
    "MarginScenario",
    "VolShockRules",
    "SkewRules",
    "ForwardRules",
    "OptionDiscountRules",
    "UnderlyingMarginRules",
    "AccountMarginRules",
    "MarginOption",
    "MarginPerpetual",
    "MarginCollateral",
    "MarginBucket",
    "MarginAccount",
    "PortfolioMargin",
    "UnderlyingStress",
    "CloseoutAssumption",
    "MarginStress",
    "portfolio_margin",
    "stress_margin_account",
    "closeout_cost",
    "ShortOptionRules",
    "StandardMarketRules",
    "CollateralRule",
    "StandardMarginRules",
    "MarginManager",
    "RiskUniverse",
    "CollateralBalance",
    "OpenOrder",
    "StandardMarket",
    "StandardMarginAccount",
    "StandardMargin",
    "resolve_margin_manager",
    "standard_margin",
    "Measure",
    "PortfolioExplain",
    "PredictedPnl",
    "Preset",
    "Reconciliation",
    "ResetPnl",
    "Scale",
    "Scales",
    "ShiftType",
    "catalogue",
    "credit",
    "default_order",
    "delta",
    "equity",
    "explain_pnl",
    "fx",
    "inflation",
    "predicted_pnl",
    "rates",
    "reconcile",
    "reset_pnl",
    "Dimension",
    "QuantityKind",
    "AssetClass",
    "CarryRollLeg",
    "ShockRange",
    "LiquidationBoundary",
    "PartialClose",
    "PartialCloseout",
    "shock_margin_account",
    "liquidation_boundary",
    "partial_closeout",
    "SwapCreditAdjustments",
    "swap_credit_adjustments",
]
