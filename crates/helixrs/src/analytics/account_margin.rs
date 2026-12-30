//! One margin for a subaccount, under the manager and rules in force on a date.
//!
//! [`standard_margin`] and [`portfolio_margin`] each read an account of their
//! own. Here the caller states the positions once, as a [`Subaccount`], and
//! [`account_margin`] finds the manager in force, margins the account the way
//! that manager does and reports both ways in the same rows. The two methods
//! stay separate: nothing is blended.
//!
//! # What is in force
//!
//! A [`ManagerAssignment`] and a [`MarginRulebook`] each apply from their
//! `effective` time until a later one does. A manager margins by the standard
//! rules in its [`RiskUniverse`] or by the [`PortfolioManagerRules`] with its id.
//!
//! # Rows
//!
//! Every [`AccountContribution`] is either value or requirement. Value rows sum
//! to the account's mark-to-market value, and all rows sum to the margin. Value
//! is counted in full and what a method does not credit is a requirement, so the
//! rows of the two methods can be set side by side.
//!
//! # Snapshots
//!
//! A [`MarginSnapshot`] is figures the caller read elsewhere, at one time. What
//! it does not itemise is compared as one row, so the differences still sum to
//! the whole.

use jiff::Timestamp;

use super::liquidation::{
    CloseoutTerms, LiquidationBoundary, MarginShock, MarginedAccount, PartialClose,
    PartialCloseout, ShockRanges, ShockScope, liquidation_boundary, partial_closeout,
};
use super::portfolio_margin::{
    AccountMarginRules, MarginAccount, MarginBucket, MarginCollateral, MarginRate, Outcome,
    PortfolioMargin, PortfolioMarginError, UnderlyingMarginRules, confidence, number,
    portfolio_margin,
};
use super::standard_margin::{
    CollateralBalance, CollateralRule, RiskUniverse, StandardMargin, StandardMarginAccount,
    StandardMarket, resolve_margin_manager, standard_margin,
};
use crate::market::frame::{Column, Records};

/// The row for what a snapshot does not itemise.
const NOT_ITEMISED: &str = "not_itemised";
/// How many items an explanation names.
const NAMED_ITEMS: usize = 3;

/// The portfolio margin rules of one underlying.
#[derive(Clone, Debug, PartialEq)]
pub struct PortfolioMarketRules {
    /// The underlying.
    pub underlying: String,
    /// Its rules.
    pub rules: UnderlyingMarginRules,
}

/// An asset that counts as collateral under portfolio margin.
#[derive(Clone, Debug, PartialEq)]
pub struct PortfolioCollateralRule {
    /// The asset and its haircuts.
    pub rule: CollateralRule,
    /// The underlying it tracks, whose positions it offsets and whose shocks it
    /// takes. `None` where it takes its haircut only.
    pub tracks: Option<String>,
}

/// The rules of a manager that margins by portfolio.
#[derive(Clone, Debug, PartialEq)]
pub struct PortfolioManagerRules {
    /// The manager's id. A universe lists it with no standard rules.
    pub manager: String,
    /// The markets it lists.
    pub markets: Vec<PortfolioMarketRules>,
    /// The assets that count as collateral, other than the cash asset.
    pub collateral: Vec<PortfolioCollateralRule>,
    /// The charges for low confidence and a cash asset below its peg.
    pub contingency: AccountMarginRules,
}

/// Every universe and rule that applies from one time.
#[derive(Clone, Debug, PartialEq)]
pub struct MarginRulebook {
    /// When it takes over from the one before.
    pub effective: Timestamp,
    /// The risk universes.
    pub universes: Vec<RiskUniverse>,
    /// The rules of the managers that margin by portfolio.
    pub portfolio: Vec<PortfolioManagerRules>,
}

/// The manager of a subaccount from one time.
#[derive(Clone, Debug, PartialEq)]
pub struct ManagerAssignment {
    /// The subaccount.
    pub subaccount: String,
    /// The id of its manager.
    pub manager: String,
    /// When it takes over from the one before.
    pub effective: Timestamp,
}

/// What a subaccount holds, whichever way it is margined.
#[derive(Clone, Debug, PartialEq)]
pub struct Subaccount {
    /// Its id.
    pub id: String,
    /// The balance of the cash asset, negative when borrowed.
    pub cash: f64,
    /// The price of the cash asset, one at its peg.
    pub cash_price: f64,
    /// Everything else held or borrowed.
    pub collateral: Vec<CollateralBalance>,
    /// One market per underlying. Portfolio margin takes no open orders.
    pub markets: Vec<StandardMarket>,
}

/// How a manager margins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarginMethod {
    /// By [`standard_margin`].
    Standard,
    /// By [`portfolio_margin`].
    Portfolio,
}

impl MarginMethod {
    /// Its name in a report.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Portfolio => "portfolio",
        }
    }
}

/// The manager in force for a subaccount.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectiveManager {
    /// Its id.
    pub manager: String,
    /// The universe it belongs to.
    pub universe: RiskUniverse,
    /// When it became the subaccount's.
    pub assigned: Timestamp,
    /// When its rules took effect.
    pub rules_effective: Timestamp,
    /// Its rules where it margins by portfolio. `None` where it margins by the
    /// standard rules in `universe`.
    pub portfolio: Option<PortfolioManagerRules>,
}

/// The result of the method that margined an account.
#[derive(Clone, Debug, PartialEq)]
pub enum MarginDetail {
    /// Of [`standard_margin`].
    Standard(StandardMargin),
    /// Of [`portfolio_margin`].
    Portfolio(PortfolioMargin),
}

/// One addend of an account's two margin figures.
#[derive(Clone, Debug, PartialEq)]
pub struct AccountContribution {
    /// The market, or `None` for the whole account.
    pub underlying: Option<String>,
    /// What it is.
    pub item: &'static str,
    /// The position, asset or expiry it is for, or blank for all of them.
    pub position: String,
    /// Whether it is part of the account's value, or else of a requirement.
    pub is_value: bool,
    /// What it adds to initial margin.
    pub initial: f64,
    /// What it adds to maintenance margin.
    pub maintenance: f64,
}

/// The margin of a subaccount at one time.
#[derive(Clone, Debug, PartialEq)]
pub struct AccountMargin {
    /// The subaccount as given.
    pub subaccount: Subaccount,
    /// The time it is margined at.
    pub as_of: Timestamp,
    /// The manager in force then.
    pub manager: EffectiveManager,
    /// The account as its method reads it.
    pub account: MarginedAccount,
    /// The result of that method.
    pub detail: MarginDetail,
    /// The addends, which sum to the two margin figures.
    pub contributions: Vec<AccountContribution>,
}

/// Moves to apply together to an account.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccountStress {
    /// What a move of spot or volatility reaches.
    pub scope: ShockScope,
    /// The moves of spot, volatility and collateral.
    pub shock: MarginShock,
    /// A cap, zero to one, on the confidence of every feed.
    pub confidence: Option<f64>,
    /// What closing every option and perpetual would cost, taken from margin.
    pub closeout: Option<CloseoutTerms>,
}

/// What one move does to the margin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StressEffect {
    /// The move, or `interaction` for what the moves do only together.
    pub effect: &'static str,
    /// The change in initial margin.
    pub initial: f64,
    /// The change in maintenance margin.
    pub maintenance: f64,
}

/// The margin of an account before and after a stress.
#[derive(Clone, Debug, PartialEq)]
pub struct StressedAccountMargin {
    /// Initial margin before.
    pub initial_before: f64,
    /// Maintenance margin before.
    pub maintenance_before: f64,
    /// Each move on its own and then what they do only together, which sum to
    /// the change.
    pub effects: Vec<StressEffect>,
}

/// One figure of a [`MarginSnapshot`], as an addend to margin: negative for a
/// charge.
#[derive(Clone, Debug, PartialEq)]
pub struct SnapshotFigure {
    /// The market, or `None` for the whole account.
    pub underlying: Option<String>,
    /// The name of an [`AccountContribution`], or any other. One the model does
    /// not have is compared with zero.
    pub item: String,
    /// The position, or `None` for all of the item's together.
    pub position: Option<String>,
    /// What it adds to initial margin.
    pub initial: f64,
    /// What it adds to maintenance margin.
    pub maintenance: f64,
}

/// An account's margin as stated elsewhere at one time.
#[derive(Clone, Debug, PartialEq)]
pub struct MarginSnapshot {
    /// The subaccount.
    pub subaccount: String,
    /// The time it is of.
    pub as_of: Timestamp,
    /// The asset every amount is in.
    pub settlement: String,
    /// Initial margin before open orders, positive while covered.
    pub initial_margin: f64,
    /// Maintenance margin, positive while covered.
    pub maintenance_margin: f64,
    /// What it itemises, which can be nothing.
    pub figures: Vec<SnapshotFigure>,
}

/// One item on the two sides of a [`MarginComparison`].
#[derive(Clone, Debug, PartialEq)]
pub struct MarginDifference {
    /// The market, or `None` for the whole account.
    pub underlying: Option<String>,
    /// What it is.
    pub item: String,
    /// The position, or blank for all of them.
    pub position: String,
    /// What it adds to the margins of the base.
    pub base: MarginRate,
    /// What it adds to the margins of the other.
    pub other: MarginRate,
}

/// Why two margins differ, item by item.
#[derive(Clone, Debug, PartialEq)]
pub struct MarginComparison {
    /// What the base is.
    pub base_name: String,
    /// What the other is.
    pub other_name: String,
    /// The margins of the base.
    pub base: MarginRate,
    /// The margins of the other.
    pub other: MarginRate,
    /// The items, whose differences sum to that of the margins.
    pub differences: Vec<MarginDifference>,
}

/// The latest of `items` to have taken effect by `as_of`.
fn in_force<'a, T>(
    items: impl Iterator<Item = &'a T>,
    effective: fn(&T) -> Timestamp,
    as_of: Timestamp,
    what: &str,
) -> Outcome<&'a T> {
    let started: Vec<&T> = items.filter(|i| effective(i) <= as_of).collect();
    let latest = started.iter().copied().max_by_key(|i| effective(i));
    let latest = latest.ok_or_else(|| PortfolioMarginError::NotInForce {
        what: what.to_owned(),
        at: as_of,
    })?;
    let from = effective(latest);
    if started.iter().filter(|i| effective(i) == from).count() > 1 {
        return Err(PortfolioMarginError::SameEffective {
            what: what.to_owned(),
            effective: from,
        });
    }
    Ok(latest)
}

/// The manager in force for `subaccount` at `as_of`, with its universe and rules.
///
/// # Errors
///
/// [`PortfolioMarginError`] where no assignment or rulebook has taken effect, two
/// of either take effect at the same time, the rulebook in force does not have
/// the manager in exactly one universe, or the manager does not have either
/// standard or portfolio rules.
pub fn resolve_subaccount_manager(
    subaccount: &str,
    assignments: &[ManagerAssignment],
    rulebooks: &[MarginRulebook],
    as_of: Timestamp,
) -> Result<EffectiveManager, PortfolioMarginError> {
    let assignment = in_force(
        assignments.iter().filter(|a| a.subaccount == subaccount),
        |a| a.effective,
        as_of,
        &format!("manager of {subaccount}"),
    )?;
    let rulebook = in_force(rulebooks.iter(), |r| r.effective, as_of, "margin rulebook")?;
    let (universe, manager) = resolve_margin_manager(&rulebook.universes, &assignment.manager)?;
    let mut portfolio = rulebook
        .portfolio
        .iter()
        .filter(|p| p.manager == manager.id);
    let portfolio = match (&manager.rules, portfolio.next(), portfolio.next()) {
        (Some(_), None, _) => None,
        (None, Some(rules), None) => Some(rules.clone()),
        _ => {
            return Err(PortfolioMarginError::ManagerRules {
                manager: manager.id.clone(),
            });
        }
    };
    Ok(EffectiveManager {
        manager: manager.id.clone(),
        universe: universe.clone(),
        assigned: assignment.effective,
        rules_effective: rulebook.effective,
        portfolio,
    })
}

impl EffectiveManager {
    /// How it margins.
    #[must_use]
    pub fn method(&self) -> MarginMethod {
        if self.portfolio.is_some() {
            MarginMethod::Portfolio
        } else {
            MarginMethod::Standard
        }
    }

    /// The subaccount as this manager's method reads it.
    fn margined(&self, held: &Subaccount) -> Outcome<MarginedAccount> {
        match &self.portfolio {
            None => Ok(MarginedAccount::Standard {
                account: StandardMarginAccount {
                    manager: self.manager.clone(),
                    cash: held.cash,
                    cash_price: held.cash_price,
                    collateral: held.collateral.clone(),
                    markets: held.markets.clone(),
                },
                universes: vec![self.universe.clone()],
            }),
            Some(rules) => rules
                .account(held, &self.universe.settlement)
                .map(MarginedAccount::Portfolio),
        }
    }
}

impl PortfolioManagerRules {
    fn not_listed(&self, name: String) -> PortfolioMarginError {
        PortfolioMarginError::NotListed {
            name,
            manager: self.manager.clone(),
        }
    }

    fn account(&self, held: &Subaccount, settlement: &str) -> Outcome<MarginAccount> {
        let mut buckets = Vec::with_capacity(held.markets.len());
        for market in &held.markets {
            if !market.orders.is_empty() {
                return Err(PortfolioMarginError::OrdersNotReserved {
                    manager: self.manager.clone(),
                    underlying: market.underlying.clone(),
                });
            }
            let mut listed = self
                .markets
                .iter()
                .filter(|m| m.underlying == market.underlying);
            let rules = match (listed.next(), listed.next()) {
                (Some(one), None) => &one.rules,
                (None, _) => return Err(self.not_listed(market.underlying.clone())),
                _ => {
                    return Err(PortfolioMarginError::DuplicateUnderlying {
                        underlying: market.underlying.clone(),
                    });
                }
            };
            buckets.push(MarginBucket {
                underlying: market.underlying.clone(),
                spot: market.spot,
                spot_confidence: market.spot_confidence,
                perpetual_confidence: market.perpetual_confidence,
                options: market.options.clone(),
                perpetuals: market.perpetuals.clone(),
                collateral: Vec::new(),
                rules: rules.clone(),
            });
        }
        let mut collateral = Vec::new();
        for balance in &held.collateral {
            let (counted, tracks) = self.collateral(balance)?;
            let Some(underlying) = tracks else {
                collateral.push(counted);
                continue;
            };
            let bucket = buckets.iter_mut().find(|b| b.underlying == *underlying);
            let bucket = bucket.ok_or_else(|| PortfolioMarginError::NoMarket {
                asset: balance.asset.clone(),
                underlying: underlying.clone(),
            })?;
            bucket.collateral.push(counted);
        }
        Ok(MarginAccount {
            settlement: settlement.to_owned(),
            cash: held.cash,
            cash_price: held.cash_price,
            buckets,
            collateral,
            rules: self.contingency,
        })
    }

    /// The balance with its haircut, and the underlying it tracks.
    fn collateral(&self, held: &CollateralBalance) -> Outcome<(MarginCollateral, Option<&String>)> {
        let mut listed = self
            .collateral
            .iter()
            .filter(|c| c.rule.asset == held.asset);
        let (listed, None) = (listed.next(), listed.next()) else {
            return Err(PortfolioMarginError::DuplicateUnderlying {
                underlying: held.asset.clone(),
            });
        };
        let counted = |haircut, confidence| MarginCollateral {
            asset: held.asset.clone(),
            quantity: held.quantity,
            price: held.price,
            confidence,
            haircut,
        };
        let borrowed = held.quantity < 0.0;
        let Some(listed) = listed.filter(|c| !borrowed || c.rule.borrow_haircut.is_some()) else {
            if borrowed {
                return Err(self.not_listed(format!("{} to borrow", held.asset)));
            }
            // Nothing is credited for it, so nothing is charged on its feed.
            confidence("collateral confidence", held.confidence)?;
            let none = MarginRate {
                initial: 1.0,
                maintenance: 1.0,
            };
            return Ok((counted(none, 1.0), None));
        };
        let haircut = listed.rule.borrow_haircut.filter(|_| borrowed);
        let haircut = haircut.unwrap_or(listed.rule.haircut);
        if !borrowed {
            confidence("haircut", haircut.initial)?;
            confidence("haircut", haircut.maintenance)?;
        }
        Ok((counted(haircut, held.confidence), listed.tracks.as_ref()))
    }
}

impl MarginDetail {
    fn read(account: &MarginedAccount, as_of: Timestamp) -> Outcome<Self> {
        match account {
            MarginedAccount::Standard { account, universes } => {
                standard_margin(account, universes, as_of).map(Self::Standard)
            }
            MarginedAccount::Portfolio(account) => {
                portfolio_margin(account, as_of).map(Self::Portfolio)
            }
        }
    }

    fn margins(&self) -> MarginRate {
        let (initial, maintenance) = match self {
            Self::Standard(m) => (m.initial_margin, m.maintenance_margin),
            Self::Portfolio(m) => (m.initial_margin, m.maintenance_margin),
        };
        MarginRate {
            initial,
            maintenance,
        }
    }
}

/// The rows of an account as they are gathered.
#[derive(Default)]
struct Rows(Vec<AccountContribution>);

impl Rows {
    fn add(
        &mut self,
        underlying: Option<&str>,
        item: &'static str,
        position: &str,
        (initial, maintenance): (f64, f64),
    ) {
        self.0.push(AccountContribution {
            underlying: underlying.map(str::to_owned),
            item,
            position: position.to_owned(),
            is_value: false,
            // Adding zero turns a negative zero into zero.
            initial: initial + 0.0,
            maintenance: maintenance + 0.0,
        });
    }

    /// A row that is not there when nothing is charged.
    fn charge(
        &mut self,
        underlying: Option<&str>,
        item: &'static str,
        position: &str,
        charged: (f64, f64),
    ) {
        if charged != (0.0, 0.0) {
            self.add(underlying, item, position, charged);
        }
    }

    fn value(&mut self, underlying: Option<&str>, item: &'static str, position: &str, value: f64) {
        self.add(underlying, item, position, (value, value));
        if let Some(row) = self.0.last_mut() {
            row.is_value = true;
        }
    }
}

/// The account's value, then what is required of it.
fn contributions(
    held: &Subaccount,
    account: &MarginedAccount,
    detail: &MarginDetail,
    settlement: &str,
    as_of: Timestamp,
) -> Vec<AccountContribution> {
    let mut rows = Rows::default();
    rows.value(None, "cash", settlement, held.cash);
    for c in &held.collateral {
        rows.value(None, "collateral_value", &c.asset, c.quantity * c.price);
    }
    // What the options of each market are worth, which standard margin credits
    // only where they are short.
    let mut option_values = Vec::with_capacity(held.markets.len());
    for market in &held.markets {
        let name = Some(market.underlying.as_str());
        let mut total = 0.0;
        for o in &market.options {
            let mut value = o.value(o.forward, o.vol, o.contract.expiry_years(as_of));
            if matches!(detail, MarginDetail::Standard(_)) {
                // Standard margin takes a negative rate as zero.
                value *= o.discount.min(1.0) / o.discount;
            }
            total += value;
            rows.value(name, "option_value", &o.label, value);
        }
        option_values.push((market.underlying.as_str(), total));
        for p in &market.perpetuals {
            rows.value(name, "perpetual_pnl", &p.label, p.unsettled);
        }
    }
    match (detail, account) {
        (MarginDetail::Standard(margin), _) => {
            standard_charges(&mut rows, held, margin, &option_values);
        }
        (MarginDetail::Portfolio(margin), MarginedAccount::Portfolio(account)) => {
            portfolio_charges(&mut rows, account, margin);
        }
        (MarginDetail::Portfolio(_), MarginedAccount::Standard { .. }) => {
            unreachable!("an account is margined by its own method")
        }
    }
    rows.0
}

fn standard_charges(
    rows: &mut Rows,
    held: &Subaccount,
    margin: &StandardMargin,
    option_values: &[(&str, f64)],
) {
    // One row per balance, in the order they are held.
    let credited = margin
        .contributions
        .iter()
        .filter(|c| matches!(c.item, "collateral" | "ineligible_collateral"));
    for (balance, credited) in held.collateral.iter().zip(credited) {
        let value = balance.quantity * balance.price;
        let haircut = (credited.initial - value, credited.maintenance - value);
        rows.charge(None, "collateral_haircut", &balance.asset, haircut);
    }
    for &(underlying, value) in option_values {
        let shorts = margin.contributions.iter().filter(|c| {
            c.item == "short_option_value" && c.underlying.as_deref() == Some(underlying)
        });
        let not_credited = shorts.map(|c| c.initial).sum::<f64>() - value;
        // One that is zero but for rounding is zero.
        if not_credited.abs() > 1e-12 * value.abs() {
            let charged = (not_credited, not_credited);
            rows.add(Some(underlying), "long_option_not_credited", "", charged);
        }
    }
    for c in &margin.contributions {
        match c.item {
            "cash"
            | "collateral"
            | "ineligible_collateral"
            | "short_option_value"
            | "perpetual_pnl" => {}
            item => rows.charge(
                c.underlying.as_deref(),
                item,
                // The market's perpetuals are charged as one.
                if Some(c.position.as_str()) == c.underlying.as_deref() {
                    ""
                } else {
                    &c.position
                },
                (c.initial, c.maintenance),
            ),
        }
    }
}

fn portfolio_charges(rows: &mut Rows, account: &MarginAccount, margin: &PortfolioMargin) {
    let inside = account.buckets.iter().flat_map(|b| &b.collateral);
    for c in inside.chain(&account.collateral) {
        let value = (c.quantity * c.price).abs();
        let haircut = (-value * c.haircut.initial, -value * c.haircut.maintenance);
        rows.charge(None, "collateral_haircut", &c.asset, haircut);
    }
    for (bucket, read) in account.buckets.iter().zip(&margin.buckets) {
        let factor = bucket.rules.loss_factor;
        for p in &read.positions {
            let loss = (
                p.worst_pnl * factor.initial,
                p.worst_pnl * factor.maintenance,
            );
            rows.charge(Some(&bucket.underlying), "worst_loss", &p.label, loss);
        }
    }
    for c in &margin.contributions {
        let item = match c.item {
            "mark_to_market" | "worst_loss" | "collateral" => continue,
            // The names standard margin gives the same charges.
            "perpetuals" => "perpetual",
            "short_options" => "short_option",
            item => item,
        };
        let charged = (c.initial, c.maintenance);
        rows.charge(c.underlying.as_deref(), item, "", charged);
    }
}

/// The margin of `subaccount` at `as_of`, by the method and rules of the manager
/// in force for it then.
///
/// # Errors
///
/// [`PortfolioMarginError`] as for [`resolve_subaccount_manager`] and then
/// [`standard_margin`] or [`portfolio_margin`]. Under portfolio margin it is also
/// returned for an open order, a market or a borrowed asset the manager does not
/// list, and collateral that tracks an underlying the account has no market for.
// Limitation: portfolio margin reserves nothing for open orders, so an account
// with some is refused. It matters where orders rest under such a manager: leave
// them out, and read the funds as those before any order fills.
pub fn account_margin(
    subaccount: &Subaccount,
    assignments: &[ManagerAssignment],
    rulebooks: &[MarginRulebook],
    as_of: Timestamp,
) -> Result<AccountMargin, PortfolioMarginError> {
    let manager = resolve_subaccount_manager(&subaccount.id, assignments, rulebooks, as_of)?;
    let account = manager.margined(subaccount)?;
    let detail = MarginDetail::read(&account, as_of)?;
    let settlement = &manager.universe.settlement;
    let contributions = contributions(subaccount, &account, &detail, settlement, as_of);
    Ok(AccountMargin {
        subaccount: subaccount.clone(),
        as_of,
        account,
        detail,
        contributions,
        manager,
    })
}

impl AccountMargin {
    /// How it was margined.
    #[must_use]
    pub fn method(&self) -> MarginMethod {
        self.manager.method()
    }

    /// The asset every amount is in.
    #[must_use]
    pub fn settlement(&self) -> &str {
        &self.manager.universe.settlement
    }

    /// The value of the account before any requirement.
    #[must_use]
    pub fn mark_to_market(&self) -> f64 {
        match &self.detail {
            MarginDetail::Standard(m) => m.mark_to_market,
            MarginDetail::Portfolio(m) => m.mark_to_market,
        }
    }

    /// What is left after the initial requirement, before open orders.
    #[must_use]
    pub fn initial_margin(&self) -> f64 {
        self.detail.margins().initial
    }

    /// What is left after the maintenance requirement.
    #[must_use]
    pub fn maintenance_margin(&self) -> f64 {
        self.detail.margins().maintenance
    }

    /// Initial margin after open orders. New risk needs it to be positive.
    #[must_use]
    pub fn available_funds(&self) -> f64 {
        match &self.detail {
            MarginDetail::Standard(m) => m.available_funds(),
            MarginDetail::Portfolio(m) => m.initial_margin,
        }
    }

    /// Whether the maintenance requirement is not met.
    #[must_use]
    pub fn breached(&self) -> bool {
        self.maintenance_margin() < 0.0
    }

    /// Where the maintenance requirement is breached, by [`liquidation_boundary`].
    ///
    /// # Errors
    ///
    /// As for [`liquidation_boundary`].
    pub fn liquidation_boundary(
        &self,
        scope: &ShockScope,
        ranges: &ShockRanges,
    ) -> Result<LiquidationBoundary, PortfolioMarginError> {
        liquidation_boundary(&self.account, scope, ranges, self.as_of)
    }

    /// The account after part of it is closed, by [`partial_closeout`].
    ///
    /// # Errors
    ///
    /// As for [`partial_closeout`].
    pub fn partial_closeout(
        &self,
        closes: &[PartialClose],
        terms: &CloseoutTerms,
    ) -> Result<PartialCloseout, PortfolioMarginError> {
        partial_closeout(&self.account, closes, terms, self.as_of)
    }

    /// The margin after some of the moves in `stress`.
    fn under(
        &self,
        scope: &ShockScope,
        shock: &MarginShock,
        cap: Option<f64>,
        closeout: Option<&CloseoutTerms>,
    ) -> Outcome<MarginRate> {
        let mut held = self.subaccount.clone();
        // Open orders are read only for the reserve, which is not here.
        for market in &mut held.markets {
            market.orders.clear();
        }
        if let Some(cap) = cap {
            let lower = |feed: &mut f64| *feed = feed.min(cap);
            for c in &mut held.collateral {
                lower(&mut c.confidence);
            }
            for market in &mut held.markets {
                lower(&mut market.spot_confidence);
                lower(&mut market.perpetual_confidence);
                for o in &mut market.options {
                    lower(&mut o.confidence);
                }
            }
        }
        let account = self.manager.margined(&held)?.shocked(scope, shock)?;
        let margins = MarginDetail::read(&account, self.as_of)?.margins();
        let cost = match closeout {
            None => 0.0,
            Some(terms) => {
                partial_closeout(&account, &self.everything(), terms, self.as_of)?.cost()
            }
        };
        Ok(MarginRate {
            initial: margins.initial + cost,
            maintenance: margins.maintenance + cost,
        })
    }

    /// A close of every option and perpetual in full.
    fn everything(&self) -> Vec<PartialClose> {
        let markets = self.subaccount.markets.iter();
        markets
            .flat_map(|m| {
                let options = m.options.iter().map(|o| &o.label);
                let labels = options.chain(m.perpetuals.iter().map(|p| &p.label));
                labels.map(|label| PartialClose {
                    underlying: m.underlying.clone(),
                    label: label.clone(),
                    fraction: 1.0,
                })
            })
            .collect()
    }

    /// What each move in `stress` does to the margin on its own, and what they do
    /// only together. Each is margined again in full.
    ///
    /// Low confidence adds to the initial requirement only. The cost of closing
    /// is not a requirement of either method: it is what the margin would have to
    /// absorb if every option and perpetual were closed at once.
    ///
    /// # Errors
    ///
    /// [`PortfolioMarginError`] as for [`MarginedAccount::shocked`] and
    /// [`partial_closeout`], and for a confidence outside zero to one.
    pub fn stress(
        &self,
        stress: &AccountStress,
    ) -> Result<StressedAccountMargin, PortfolioMarginError> {
        let AccountStress {
            scope,
            shock,
            confidence: cap,
            closeout,
        } = stress;
        if let Some(cap) = cap {
            confidence("confidence", *cap)?;
        }
        let none = MarginShock::default();
        let one = |shock: MarginShock| self.under(scope, &shock, None, None);
        let spot = shock.spot;
        let vol = shock.vol;
        let collateral = shock.collateral;
        let alone = [
            ("spot", one(MarginShock { spot, ..none })?),
            ("vol", one(MarginShock { vol, ..none })?),
            ("collateral", one(MarginShock { collateral, ..none })?),
            ("oracle_confidence", self.under(scope, &none, *cap, None)?),
            (
                "liquidity",
                self.under(scope, &none, None, closeout.as_ref())?,
            ),
        ];
        let together = self.under(scope, shock, *cap, closeout.as_ref())?;
        let before = self.detail.margins();
        let mut effects: Vec<_> = alone
            .into_iter()
            .map(|(effect, after)| StressEffect {
                effect,
                initial: after.initial - before.initial,
                maintenance: after.maintenance - before.maintenance,
            })
            .collect();
        let sum = |read: fn(&StressEffect) -> f64| effects.iter().map(read).sum::<f64>();
        let interaction = StressEffect {
            effect: "interaction",
            initial: together.initial - before.initial - sum(|e| e.initial),
            maintenance: together.maintenance - before.maintenance - sum(|e| e.maintenance),
        };
        effects.push(interaction);
        Ok(StressedAccountMargin {
            initial_before: before.initial,
            maintenance_before: before.maintenance,
            effects,
        })
    }

    /// The addends, one row each, with `underlying` blank for the whole account.
    /// `initial` and `maintenance` sum to the two margin figures, and over the
    /// rows whose `kind` is `value` to the account's value.
    #[must_use]
    pub fn records(&self) -> Records {
        let rows = &self.contributions;
        let text = |read: fn(&AccountContribution) -> &str| {
            Column::Text(rows.iter().map(|r| read(r).to_owned()).collect())
        };
        let number =
            |read: fn(&AccountContribution) -> f64| Column::Number(rows.iter().map(read).collect());
        Records::new(vec![
            (
                "underlying",
                text(|r| r.underlying.as_deref().unwrap_or_default()),
            ),
            ("item", text(|r| r.item)),
            ("position", text(|r| &r.position)),
            (
                "kind",
                text(|r| if r.is_value { "value" } else { "requirement" }),
            ),
            ("initial", number(|r| r.initial)),
            ("maintenance", number(|r| r.maintenance)),
        ])
    }
}

impl StressedAccountMargin {
    /// Initial margin after every move together.
    #[must_use]
    pub fn initial_after(&self) -> f64 {
        self.initial_before + self.effects.iter().map(|e| e.initial).sum::<f64>()
    }

    /// Maintenance margin after every move together.
    #[must_use]
    pub fn maintenance_after(&self) -> f64 {
        self.maintenance_before + self.effects.iter().map(|e| e.maintenance).sum::<f64>()
    }

    /// One row per move, and `interaction` for what they do only together.
    #[must_use]
    pub fn records(&self) -> Records {
        let rows = &self.effects;
        Records::new(vec![
            (
                "effect",
                Column::Text(rows.iter().map(|e| e.effect.to_owned()).collect()),
            ),
            (
                "initial",
                Column::Number(rows.iter().map(|e| e.initial).collect()),
            ),
            (
                "maintenance",
                Column::Number(rows.iter().map(|e| e.maintenance).collect()),
            ),
        ])
    }
}

fn plus(a: MarginRate, b: MarginRate) -> MarginRate {
    MarginRate {
        initial: a.initial + b.initial,
        maintenance: a.maintenance + b.maintenance,
    }
}

fn minus(a: MarginRate, b: MarginRate) -> MarginRate {
    MarginRate {
        initial: a.initial - b.initial,
        maintenance: a.maintenance - b.maintenance,
    }
}

const NOTHING: MarginRate = MarginRate {
    initial: 0.0,
    maintenance: 0.0,
};

/// The row of `rows` for one item, added where it is not there yet.
fn row<'a>(
    rows: &'a mut Vec<MarginDifference>,
    underlying: Option<&str>,
    item: &str,
    position: &str,
) -> &'a mut MarginDifference {
    let same = |r: &MarginDifference| {
        r.underlying.as_deref() == underlying && r.item == item && r.position == position
    };
    let place = rows.iter().position(same).unwrap_or_else(|| {
        rows.push(MarginDifference {
            underlying: underlying.map(str::to_owned),
            item: item.to_owned(),
            position: position.to_owned(),
            base: NOTHING,
            other: NOTHING,
        });
        rows.len() - 1
    });
    &mut rows[place]
}

fn comparable(what: &'static str, base: &str, other: &str) -> Outcome<()> {
    if base == other {
        return Ok(());
    }
    Err(PortfolioMarginError::NotComparable {
        what,
        base: base.to_owned(),
        other: other.to_owned(),
    })
}

/// Why the margin of `other` differs from that of `base`, position by position.
/// They can be two accounts, or one under two managers or at two times.
///
/// Items are matched by market, name and position, so give a position the same
/// label in both accounts to set it against itself.
///
/// # Errors
///
/// [`PortfolioMarginError::NotComparable`] where they are not in one asset.
pub fn compare_margins(
    base: &AccountMargin,
    other: &AccountMargin,
) -> Result<MarginComparison, PortfolioMarginError> {
    comparable("the cash asset", base.settlement(), other.settlement())?;
    let mut differences = Vec::new();
    for (margin, is_base) in [(base, true), (other, false)] {
        for c in &margin.contributions {
            let row = row(
                &mut differences,
                c.underlying.as_deref(),
                c.item,
                &c.position,
            );
            let side = if is_base {
                &mut row.base
            } else {
                &mut row.other
            };
            *side = plus(*side, c.margins());
        }
    }
    let name = |m: &AccountMargin| format!("{} ({})", m.subaccount.id, m.method().code());
    Ok(MarginComparison {
        base_name: name(base),
        other_name: name(other),
        base: base.detail.margins(),
        other: other.detail.margins(),
        differences,
    })
}

impl AccountContribution {
    fn margins(&self) -> MarginRate {
        MarginRate {
            initial: self.initial,
            maintenance: self.maintenance,
        }
    }
}

impl SnapshotFigure {
    fn covers(&self, underlying: Option<&str>, item: &str, position: &str) -> bool {
        self.underlying.as_deref() == underlying
            && self.item == item
            && self.position.as_deref().is_none_or(|p| p == position)
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.underlying == other.underlying
            && self.item == other.item
            && (self.position.is_none()
                || other.position.is_none()
                || self.position == other.position)
    }
}

/// Why `margin` differs from `snapshot`, which is the base, item by item.
///
/// An item is as fine as the snapshot gives it. All it does not itemise, on
/// either side, is in one `not_itemised` row.
///
/// # Errors
///
/// [`PortfolioMarginError`] where they are not of one subaccount, time and cash
/// asset, for a figure that is not finite, and for two that overlap.
pub fn compare_to_snapshot(
    margin: &AccountMargin,
    snapshot: &MarginSnapshot,
) -> Result<MarginComparison, PortfolioMarginError> {
    comparable(
        "the subaccount",
        &snapshot.subaccount,
        &margin.subaccount.id,
    )?;
    comparable(
        "the time",
        &snapshot.as_of.to_string(),
        &margin.as_of.to_string(),
    )?;
    comparable("the cash asset", &snapshot.settlement, margin.settlement())?;
    let stated = MarginRate {
        initial: snapshot.initial_margin,
        maintenance: snapshot.maintenance_margin,
    };
    number("snapshot margin", stated.initial, true)?;
    number("snapshot margin", stated.maintenance, true)?;
    let mut differences = Vec::with_capacity(snapshot.figures.len() + 1);
    for (i, figure) in snapshot.figures.iter().enumerate() {
        number("snapshot figure", figure.initial, true)?;
        number("snapshot figure", figure.maintenance, true)?;
        if snapshot.figures[..i].iter().any(|f| f.overlaps(figure)) {
            return Err(PortfolioMarginError::OverlappingFigures {
                item: figure.item.clone(),
            });
        }
        let modelled = margin
            .contributions
            .iter()
            .filter(|c| figure.covers(c.underlying.as_deref(), c.item, &c.position));
        differences.push(MarginDifference {
            underlying: figure.underlying.clone(),
            item: figure.item.clone(),
            position: figure.position.clone().unwrap_or_default(),
            base: MarginRate {
                initial: figure.initial,
                maintenance: figure.maintenance,
            },
            other: modelled.fold(NOTHING, |sum, c| plus(sum, c.margins())),
        });
    }
    let modelled = margin.detail.margins();
    let itemised = |read: fn(&MarginDifference) -> MarginRate| {
        differences.iter().map(read).fold(NOTHING, plus)
    };
    let rest = MarginDifference {
        underlying: None,
        item: NOT_ITEMISED.to_owned(),
        position: String::new(),
        base: minus(stated, itemised(|d| d.base)),
        other: minus(modelled, itemised(|d| d.other)),
    };
    differences.push(rest);
    Ok(MarginComparison {
        base_name: format!("the snapshot of {}", snapshot.subaccount),
        other_name: format!("the model ({})", margin.method().code()),
        base: stated,
        other: modelled,
        differences,
    })
}

impl MarginDifference {
    /// The other less the base.
    #[must_use]
    pub fn change(&self) -> MarginRate {
        minus(self.other, self.base)
    }
}

impl MarginComparison {
    /// The margins of the other less those of the base.
    #[must_use]
    pub fn change(&self) -> MarginRate {
        minus(self.other, self.base)
    }

    /// The differences with the positions of each item summed.
    #[must_use]
    pub fn by_item(&self) -> Vec<MarginDifference> {
        let mut items = Vec::new();
        for d in &self.differences {
            let row = row(&mut items, d.underlying.as_deref(), &d.item, "");
            row.base = plus(row.base, d.base);
            row.other = plus(row.other, d.other);
        }
        items
    }

    /// The difference in maintenance margin in words: the two figures, whether
    /// each is breached, and the items that make the most of it.
    #[must_use]
    pub fn explanation(&self) -> String {
        let side = |name: &str, margin: f64| {
            let state = if margin < 0.0 { "breached" } else { "covered" };
            format!("{name} has maintenance margin {margin:.2} and is {state}")
        };
        let change = self.change().maintenance;
        let mut items: Vec<(String, f64)> = self
            .by_item()
            .into_iter()
            .map(|d| {
                let name = match &d.underlying {
                    Some(underlying) => format!("{} on {underlying}", d.item),
                    None => d.item.clone(),
                };
                (name, d.change().maintenance)
            })
            // What rounds to nothing explains nothing.
            .filter(|(_, change)| change.abs() >= 0.005)
            .collect();
        items.sort_by(|a, b| b.1.abs().total_cmp(&a.1.abs()));
        let mut parts: Vec<String> = items
            .iter()
            .take(NAMED_ITEMS)
            .map(|(name, change)| format!("{name} {change:+.2}"))
            .collect();
        if items.len() > NAMED_ITEMS {
            let rest: f64 = items[NAMED_ITEMS..].iter().map(|(_, change)| change).sum();
            parts.push(format!("everything else {rest:+.2}"));
        }
        let causes = if parts.is_empty() {
            "no item differs".to_owned()
        } else {
            parts.join(", ")
        };
        format!(
            "{}; {}. The difference is {change:+.2}: {causes}",
            side(&self.base_name, self.base.maintenance),
            side(&self.other_name, self.other.maintenance),
        )
    }

    /// One row per item and position. `initial` and `maintenance` are the other
    /// less the base, and sum to the differences between the margins.
    #[must_use]
    pub fn records(&self) -> Records {
        difference_records(&self.differences)
    }

    /// [`records`](Self::records) with the positions of each item summed.
    #[must_use]
    pub fn item_records(&self) -> Records {
        difference_records(&self.by_item())
    }
}

fn difference_records(rows: &[MarginDifference]) -> Records {
    let text = |read: fn(&MarginDifference) -> &str| {
        Column::Text(rows.iter().map(|r| read(r).to_owned()).collect())
    };
    let number =
        |read: fn(&MarginDifference) -> f64| Column::Number(rows.iter().map(read).collect());
    Records::new(vec![
        (
            "underlying",
            text(|r| r.underlying.as_deref().unwrap_or_default()),
        ),
        ("item", text(|r| &r.item)),
        ("position", text(|r| &r.position)),
        ("base_initial", number(|r| r.base.initial)),
        ("other_initial", number(|r| r.other.initial)),
        ("initial", number(|r| r.change().initial)),
        ("base_maintenance", number(|r| r.base.maintenance)),
        ("other_maintenance", number(|r| r.other.maintenance)),
        ("maintenance", number(|r| r.change().maintenance)),
    ])
}
