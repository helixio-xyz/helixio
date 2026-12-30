//! How far an account is from a maintenance breach, and what closing part of it
//! does.
//!
//! An account is covered while its maintenance margin is zero or more, and
//! breached below that. The margin is [`standard_margin`]'s or
//! [`portfolio_margin`]'s, worked out again in full at every shock. Open orders
//! are not read, since they add to initial margin only.
//!
//! # Shocks
//!
//! Three relative moves, applied together: spot, which carries forwards,
//! perpetual prices and the collateral that tracks it; every volatility; and a
//! further move of every collateral price. Time, discount factors, haircuts and
//! the cash asset stay as they are.
//!
//! # One number or a surface
//!
//! [`LiquidationBoundary::threshold`] is given only where one factor alone moves
//! the margin and the breach is crossed once. Otherwise
//! [`LiquidationBoundary::reasons`] says why not, and the surface holds every
//! spot move at which coverage changes, for each move of volatility and
//! collateral.
//!
//! # Partial closeout
//!
//! [`partial_closeout`] trades part of the positions named at their mark, less
//! slippage and fees, and margins what is left.

use jiff::Timestamp;

use super::portfolio_margin::{
    CloseoutAssumption, MarginAccount, MarginCollateral, MarginOption, MarginPerpetual, Outcome,
    PortfolioMarginError, check_named, not_negative, number, portfolio_margin,
};
use super::standard_margin::{
    OrderedPosition, RiskUniverse, StandardMarginAccount, standard_margin,
};
use crate::market::frame::{Column, Records};

/// The most steps in a [`ShockRange`].
const MAX_STEPS: u32 = 200;
/// How closely a crossing is found, as a relative move.
const SHOCK_TOLERANCE: f64 = 1e-12;

/// An account and what margins it.
#[derive(Clone, Debug, PartialEq)]
pub enum MarginedAccount {
    /// By [`standard_margin`].
    Standard {
        /// The account.
        account: StandardMarginAccount,
        /// The risk universes in force.
        universes: Vec<RiskUniverse>,
    },
    /// By [`portfolio_margin`].
    Portfolio(MarginAccount),
}

/// A factor that is shocked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarginFactor {
    /// Spot, forwards, perpetual prices and collateral that tracks spot.
    Spot,
    /// Every volatility.
    Vol,
    /// Every collateral price, beyond any move with spot.
    Collateral,
}

impl MarginFactor {
    /// Its name in a report.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Spot => "spot",
            Self::Vol => "vol",
            Self::Collateral => "collateral",
        }
    }
}

/// What a spot or volatility shock moves.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShockScope {
    /// The one underlying that moves, or `None` for all of them together.
    pub underlying: Option<String>,
    /// Collateral that moves with spot. Collateral in a moved bucket, and any
    /// named after a moved underlying, does so without being listed.
    pub tracking: Vec<String>,
}

/// A joint relative move, such as `-0.1` for a fall of 10%.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MarginShock {
    /// The move of spot.
    pub spot: f64,
    /// The move of every volatility in scope.
    pub vol: f64,
    /// The move of every collateral price, on top of any with spot.
    pub collateral: f64,
}

/// The moves of one factor to search. Zero is always one of them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShockRange {
    /// The lowest, zero or negative.
    pub low: f64,
    /// The highest, zero or positive.
    pub high: f64,
    /// Equal steps between them, from 1 to 200.
    pub steps: u32,
}

/// The range of each factor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShockRanges {
    /// Of spot.
    pub spot: ShockRange,
    /// Of volatility.
    pub vol: ShockRange,
    /// Of collateral.
    pub collateral: ShockRange,
}

/// A move at which coverage changes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BreachCrossing {
    /// The move, on the side where the account is still covered.
    pub shock: f64,
    /// Whether moving further from zero enters a breach, or leaves one.
    pub enters: bool,
}

/// The breach along one factor, with the other two unchanged.
#[derive(Clone, Debug, PartialEq)]
pub struct FactorBreach {
    /// The factor.
    pub factor: MarginFactor,
    /// Whether it moves maintenance margin anywhere on the surface.
    pub matters: bool,
    /// Whether the margin only rises or only falls over the range.
    pub monotone: bool,
    /// Every crossing, from the lowest move up.
    pub crossings: Vec<BreachCrossing>,
}

/// The breach along spot at one move of volatility and collateral.
#[derive(Clone, Debug, PartialEq)]
pub struct SurfacePoint {
    /// The move of volatility.
    pub vol_shock: f64,
    /// The move of collateral.
    pub collateral_shock: f64,
    /// Maintenance margin there with spot unchanged.
    pub maintenance_margin: f64,
    /// Every crossing along spot, from the lowest move up.
    pub crossings: Vec<BreachCrossing>,
}

/// Why no single threshold is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoThreshold {
    /// The account is breached before any move.
    AlreadyBreached,
    /// More than one factor moves the margin.
    SeveralFactors,
    /// Coverage changes more than once along a factor.
    SeveralCrossings,
    /// No factor on its own reaches a breach in its range.
    NoBreach,
}

impl NoThreshold {
    /// Its name in a report.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::AlreadyBreached => "already_breached",
            Self::SeveralFactors => "several_factors",
            Self::SeveralCrossings => "several_crossings",
            Self::NoBreach => "no_breach",
        }
    }
}

/// Where an account's maintenance margin is breached.
#[derive(Clone, Debug, PartialEq)]
pub struct LiquidationBoundary {
    /// Maintenance margin before any move.
    pub maintenance_margin: f64,
    /// Spot, volatility and collateral, in that order.
    pub factors: Vec<FactorBreach>,
    /// One point per move of volatility and collateral.
    pub surface: Vec<SurfacePoint>,
    /// Why there is no single threshold. Empty where there is one.
    pub reasons: Vec<NoThreshold>,
}

/// Part of one option or perpetual to close.
#[derive(Clone, Debug, PartialEq)]
pub struct PartialClose {
    /// The underlying of its market or bucket.
    pub underlying: String,
    /// The caller's name for it.
    pub label: String,
    /// The part closed, above zero and at most one.
    pub fraction: f64,
}

/// What closing costs.
#[derive(Clone, Debug, PartialEq)]
pub struct CloseoutTerms {
    /// The slippage on each underlying that is closed.
    pub assumptions: Vec<CloseoutAssumption>,
    /// The fee on a perpetual, as a decimal of the size closed at spot.
    pub perpetual_fee: f64,
    /// The fee on an option, as a decimal of the size closed at spot.
    pub option_fee: f64,
}

/// One position closed in part or in full.
#[derive(Clone, Debug, PartialEq)]
pub struct ClosedPosition {
    /// The underlying.
    pub underlying: String,
    /// The caller's name for it.
    pub label: String,
    /// Contracts closed, with the sign of the position.
    pub quantity: f64,
    /// Cash received at the mark, negative when paid. For a perpetual it is the
    /// part of the unsettled P&L that is paid.
    pub proceeds: f64,
    /// The cost of slippage, zero or negative.
    pub slippage: f64,
    /// The fee, zero or negative.
    pub fee: f64,
}

/// Whether a closeout leaves the account covered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseoutOutcome {
    /// It was covered before and still is.
    StillCovered,
    /// It was breached and is now covered.
    Restored,
    /// It is breached, by no more than before.
    StillBreached,
    /// It is breached, by more than before.
    Worsened,
}

impl CloseoutOutcome {
    /// Its name in a report.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::StillCovered => "still_covered",
            Self::Restored => "restored",
            Self::StillBreached => "still_breached",
            Self::Worsened => "worsened",
        }
    }
}

/// An account before and after a partial closeout.
#[derive(Clone, Debug, PartialEq)]
pub struct PartialCloseout {
    /// Maintenance margin before.
    pub margin_before: f64,
    /// Maintenance margin of what is left.
    pub margin_after: f64,
    /// The value of the account before.
    pub value_before: f64,
    /// Its value after, lower by the slippage and fees.
    pub value_after: f64,
    /// What was closed.
    pub closed: Vec<ClosedPosition>,
    /// What is left.
    pub residual: MarginedAccount,
}

/// The value and maintenance margin of an account.
struct Reading {
    value: f64,
    margin: f64,
}

fn move_perpetual(p: &mut MarginPerpetual, spot: f64) {
    p.unsettled += p.size() * p.price * spot;
    p.price *= 1.0 + spot;
}

fn move_option(o: &mut MarginOption, shock: &MarginShock) {
    o.forward *= 1.0 + shock.spot;
    o.vol *= 1.0 + shock.vol;
}

impl MarginShock {
    fn check(&self) -> Outcome<()> {
        number("spot shock", self.spot, self.spot > -1.0)?;
        number("vol shock", self.vol, self.vol >= -1.0)?;
        number("collateral shock", self.collateral, self.collateral > -1.0)
    }
}

impl ShockScope {
    fn moves(&self, underlying: &str) -> bool {
        self.underlying.as_deref().is_none_or(|u| u == underlying)
    }
}

impl MarginedAccount {
    fn underlyings(&self) -> Vec<&str> {
        match self {
            Self::Standard { account, .. } => {
                let markets = account.markets.iter();
                markets.map(|m| m.underlying.as_str()).collect()
            }
            Self::Portfolio(account) => {
                let buckets = account.buckets.iter();
                buckets.map(|b| b.underlying.as_str()).collect()
            }
        }
    }

    fn holds_collateral(&self, asset: &str) -> bool {
        match self {
            Self::Standard { account, .. } => account.collateral.iter().any(|c| c.asset == asset),
            Self::Portfolio(account) => {
                let inside = account.buckets.iter().flat_map(|b| &b.collateral);
                inside
                    .chain(&account.collateral)
                    .any(|c: &MarginCollateral| c.asset == asset)
            }
        }
    }

    fn check_scope(&self, scope: &ShockScope) -> Outcome<()> {
        if let Some(name) = &scope.underlying {
            let known = self.underlyings().contains(&name.as_str());
            check_named(name, known, std::iter::empty())?;
        }
        for asset in &scope.tracking {
            check_named(asset, self.holds_collateral(asset), scope.tracking.iter())?;
        }
        Ok(())
    }

    /// The account at the prices and volatilities after `shock`, with the P&L of
    /// its perpetuals left unsettled. Open orders keep their limit prices.
    ///
    /// # Errors
    ///
    /// [`PortfolioMarginError`] for a move of −1 or below, other than one of −1
    /// in volatility, or a scope naming what the account does not hold.
    pub fn shocked(
        &self,
        scope: &ShockScope,
        shock: &MarginShock,
    ) -> Result<Self, PortfolioMarginError> {
        shock.check()?;
        self.check_scope(scope)?;
        Ok(self.moved(scope, shock))
    }

    fn moved(&self, scope: &ShockScope, shock: &MarginShock) -> Self {
        let tracks: Vec<&str> = self
            .underlyings()
            .into_iter()
            .filter(|u| scope.moves(u))
            .chain(scope.tracking.iter().map(String::as_str))
            .collect();
        let factor = |tracked: bool| {
            let with_spot = if tracked { 1.0 + shock.spot } else { 1.0 };
            with_spot * (1.0 + shock.collateral)
        };
        let mut moved = self.clone();
        match &mut moved {
            Self::Standard { account, .. } => {
                for c in &mut account.collateral {
                    c.price *= factor(tracks.contains(&c.asset.as_str()));
                }
                for market in &mut account.markets {
                    if !scope.moves(&market.underlying) {
                        continue;
                    }
                    market.spot *= 1.0 + shock.spot;
                    for o in &mut market.options {
                        move_option(o, shock);
                    }
                    for p in &mut market.perpetuals {
                        move_perpetual(p, shock.spot);
                    }
                    for order in &mut market.orders {
                        match &mut order.position {
                            OrderedPosition::Option(o) => move_option(o, shock),
                            OrderedPosition::Perpetual(p) => p.price *= 1.0 + shock.spot,
                        }
                    }
                }
            }
            Self::Portfolio(account) => {
                for c in &mut account.collateral {
                    c.price *= factor(tracks.contains(&c.asset.as_str()));
                }
                for bucket in &mut account.buckets {
                    let within = scope.moves(&bucket.underlying);
                    for c in &mut bucket.collateral {
                        c.price *= factor(within || tracks.contains(&c.asset.as_str()));
                    }
                    if !within {
                        continue;
                    }
                    bucket.spot *= 1.0 + shock.spot;
                    for o in &mut bucket.options {
                        move_option(o, shock);
                    }
                    for p in &mut bucket.perpetuals {
                        move_perpetual(p, shock.spot);
                    }
                }
            }
        }
        moved
    }

    /// The spot moves that bring a forward in scope to one of its strikes, where
    /// an option close to expiry bends the most.
    fn strike_moves(&self, scope: &ShockScope) -> Vec<f64> {
        let at = |o: &MarginOption| o.contract.terms().strike / o.forward - 1.0;
        match self {
            Self::Standard { account, .. } => {
                let markets = account.markets.iter();
                let moved = markets.filter(|m| scope.moves(&m.underlying));
                moved.flat_map(|m| &m.options).map(at).collect()
            }
            Self::Portfolio(account) => {
                let buckets = account.buckets.iter();
                let moved = buckets.filter(|b| scope.moves(&b.underlying));
                moved.flat_map(|b| &b.options).map(at).collect()
            }
        }
    }

    /// The account with no open orders, which maintenance margin does not read.
    fn without_orders(&self) -> Self {
        let mut account = self.clone();
        if let Self::Standard { account, .. } = &mut account {
            for market in &mut account.markets {
                market.orders.clear();
            }
        }
        account
    }

    fn read(&self, as_of: Timestamp) -> Outcome<Reading> {
        match self {
            Self::Standard { account, universes } => standard_margin(account, universes, as_of)
                .map(|m| Reading {
                    value: m.mark_to_market,
                    margin: m.maintenance_margin,
                }),
            Self::Portfolio(account) => portfolio_margin(account, as_of).map(|m| Reading {
                value: m.mark_to_market,
                margin: m.maintenance_margin,
            }),
        }
    }

    /// Takes `close` out of the account and returns what was taken, before
    /// slippage and fees.
    fn take(&mut self, close: &PartialClose) -> Outcome<(Slice, f64)> {
        let missing = || PortfolioMarginError::UnknownPosition {
            label: close.label.clone(),
            underlying: close.underlying.clone(),
        };
        let standard = matches!(self, Self::Standard { .. });
        let (options, perpetuals, spot) = match self {
            Self::Standard { account, .. } => {
                let mut markets = account.markets.iter_mut();
                let market = markets.find(|m| m.underlying == close.underlying);
                let market = market.ok_or_else(missing)?;
                (&mut market.options, &mut market.perpetuals, market.spot)
            }
            Self::Portfolio(account) => {
                let mut buckets = account.buckets.iter_mut();
                let bucket = buckets.find(|b| b.underlying == close.underlying);
                let bucket = bucket.ok_or_else(missing)?;
                (&mut bucket.options, &mut bucket.perpetuals, bucket.spot)
            }
        };
        let option = options.iter().position(|o| o.label == close.label);
        let perpetual = perpetuals.iter().position(|p| p.label == close.label);
        let named = options.iter().filter(|o| o.label == close.label).count()
            + perpetuals.iter().filter(|p| p.label == close.label).count();
        if named != 1 {
            return Err(missing());
        }
        let left = 1.0 - close.fraction;
        if let Some(i) = option {
            let mut slice = options[i].clone();
            slice.quantity *= close.fraction;
            options[i].quantity *= left;
            if left <= 0.0 {
                options.remove(i);
            }
            if standard {
                // Standard margin takes a negative rate as zero.
                slice.discount = slice.discount.min(1.0);
            }
            return Ok((Slice::Option(slice), spot));
        }
        let i = perpetual.ok_or_else(missing)?;
        let mut slice = perpetuals[i].clone();
        slice.quantity *= close.fraction;
        slice.unsettled *= close.fraction;
        perpetuals[i].quantity *= left;
        perpetuals[i].unsettled *= left;
        if left <= 0.0 {
            perpetuals.remove(i);
        }
        Ok((Slice::Perpetual(slice), spot))
    }

    fn pay(&mut self, amount: f64) {
        match self {
            Self::Standard { account, .. } => account.cash += amount,
            Self::Portfolio(account) => account.cash += amount,
        }
    }
}

/// The part of a position that is closed.
enum Slice {
    Option(MarginOption),
    Perpetual(MarginPerpetual),
}

impl ShockRange {
    fn check(&self, names: [&'static str; 3], least: f64, inclusive: bool) -> Outcome<()> {
        let above = self.low > least || inclusive && self.low >= least;
        number(names[0], self.low, above && self.low <= 0.0)?;
        number(
            names[1],
            self.high,
            self.high >= 0.0 && self.high > self.low,
        )?;
        let steps = (1..=MAX_STEPS).contains(&self.steps);
        number(names[2], f64::from(self.steps), steps)
    }

    /// The moves from the lowest up, with zero among them.
    fn moves(&self) -> Vec<f64> {
        let width = self.high - self.low;
        let mut moves: Vec<f64> = (0..=self.steps)
            .map(|i| self.low + width * f64::from(i) / f64::from(self.steps))
            // One that is zero but for rounding is zero.
            .map(|x| if x.abs() < 1e-12 * width { 0.0 } else { x })
            .collect();
        insert(&mut moves, 0.0);
        moves
    }
}

/// Adds `x` to the sorted `moves` where it is not there already.
fn insert(moves: &mut Vec<f64>, x: f64) {
    if let Err(place) = moves.binary_search_by(|other| other.total_cmp(&x)) {
        moves.insert(place, x);
    }
}

/// Every place where `margin` changes sign, given its `values` at `moves`.
///
/// Around each turning point the margin is followed to its extreme, so that a
/// breach between two moves is found.
// Limitation: a breach is missed where the margin turns more than once between
// two moves. Spot is searched at every strike too, so this matters for narrow
// breaches away from strikes, and more steps find them.
fn crossings(
    margin: &dyn Fn(f64) -> Outcome<f64>,
    moves: &[f64],
    values: &[f64],
) -> Outcome<Vec<BreachCrossing>> {
    let mut points: Vec<(f64, f64)> = moves.iter().copied().zip(values.iter().copied()).collect();
    let last = moves.len() - 1;
    for i in 0..=last {
        let (before, after) = (i.saturating_sub(1), (i + 1).min(last));
        let side = if values[i] >= 0.0 { 1.0 } else { -1.0 };
        let (here, left, right) = (
            side * values[i],
            side * values[before],
            side * values[after],
        );
        let turns = here <= left && here <= right && here < left.max(right);
        if turns && let Some(found) = other_side(margin, side, moves[before], moves[after])? {
            points.push(found);
        }
    }
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut found = Vec::new();
    for pair in points.windows(2) {
        let ((low, at_low), (high, at_high)) = (pair[0], pair[1]);
        if (at_low >= 0.0) == (at_high >= 0.0) {
            continue;
        }
        let (mut covered, mut breached) = if at_low >= 0.0 {
            (low, high)
        } else {
            (high, low)
        };
        while (covered - breached).abs() > SHOCK_TOLERANCE * low.abs().max(high.abs()).max(1.0) {
            let middle = f64::midpoint(covered, breached);
            if margin(middle)? >= 0.0 {
                covered = middle;
            } else {
                breached = middle;
            }
        }
        found.push(BreachCrossing {
            shock: covered,
            enters: breached.abs() > covered.abs(),
        });
    }
    Ok(found)
}

/// A point between `low` and `high` where the margin has the other sign than
/// `side`, by golden-section search for its extreme.
fn other_side(
    margin: &dyn Fn(f64) -> Outcome<f64>,
    side: f64,
    mut low: f64,
    mut high: f64,
) -> Outcome<Option<(f64, f64)>> {
    let ratio = 0.5 * (5.0_f64.sqrt() - 1.0);
    let crossed = |value: f64| (value >= 0.0) != (side > 0.0);
    let probe = |x: f64| margin(x).map(|value| (x, value));
    let mut left = probe(high - ratio * (high - low))?;
    let mut right = probe(low + ratio * (high - low))?;
    loop {
        for point in [left, right] {
            if crossed(point.1) {
                return Ok(Some(point));
            }
        }
        if high - low < 1e-9 * high.abs().max(1.0) {
            return Ok(None);
        }
        if side * left.1 <= side * right.1 {
            high = right.0;
            right = left;
            left = probe(high - ratio * (high - low))?;
        } else {
            low = left.0;
            left = right;
            right = probe(low + ratio * (high - low))?;
        }
    }
}

fn monotone(values: &[f64], tolerance: f64) -> bool {
    let steps = || values.windows(2).map(|w| w[1] - w[0]);
    steps().all(|d| d <= tolerance) || steps().all(|d| d >= -tolerance)
}

/// Where the maintenance margin of `account` is breached as spot, volatility and
/// collateral move over `ranges`, at `as_of`.
///
/// # Errors
///
/// [`PortfolioMarginError`] as for [`standard_margin`] or [`portfolio_margin`],
/// open orders aside, for a scope naming what the account does not hold, and for
/// a range that does not hold zero, reaches −1 (below −1 for volatility) or has
/// no steps or more than 200.
pub fn liquidation_boundary(
    account: &MarginedAccount,
    scope: &ShockScope,
    ranges: &ShockRanges,
    as_of: Timestamp,
) -> Result<LiquidationBoundary, PortfolioMarginError> {
    let ShockRanges {
        spot,
        vol,
        collateral,
    } = ranges;
    spot.check(["spot low", "spot high", "spot steps"], -1.0, false)?;
    vol.check(["vol low", "vol high", "vol steps"], -1.0, true)?;
    collateral.check(
        ["collateral low", "collateral high", "collateral steps"],
        -1.0,
        false,
    )?;
    account.check_scope(scope)?;
    let account = account.without_orders();
    let maintenance_margin = account.read(as_of)?.margin;
    let margin = |shock: MarginShock| Ok(account.moved(scope, &shock).read(as_of)?.margin);

    let (mut spots, vols, collaterals) = (spot.moves(), vol.moves(), collateral.moves());
    for at_strike in account.strike_moves(scope) {
        if at_strike > spot.low && at_strike < spot.high {
            // Adding zero turns a negative zero into zero.
            insert(&mut spots, at_strike + 0.0);
        }
    }
    let mut surface = Vec::with_capacity(vols.len() * collaterals.len());
    // The margin at every spot move, by volatility and then collateral.
    let mut grid: Vec<Vec<f64>> = Vec::with_capacity(surface.capacity());
    for &vol in &vols {
        for &collateral in &collaterals {
            let along = |spot: f64| {
                margin(MarginShock {
                    spot,
                    vol,
                    collateral,
                })
            };
            let values = spots
                .iter()
                .map(|&s| along(s))
                .collect::<Outcome<Vec<_>>>()?;
            surface.push(SurfacePoint {
                vol_shock: vol,
                collateral_shock: collateral,
                maintenance_margin: values[zero(&spots)],
                crossings: crossings(&along, &spots, &values)?,
            });
            grid.push(values);
        }
    }
    let largest = grid.iter().flatten().fold(0.0, |a: f64, b| a.max(b.abs()));
    let tolerance = 1e-9 * largest;
    let differ = |a: &[f64], b: &[f64]| a.iter().zip(b).any(|(a, b)| (a - b).abs() > tolerance);
    let width = collaterals.len();
    let (no_vol, no_collateral) = (zero(&vols) * width, zero(&collaterals));

    let breach =
        |factor, matters, moves: &[f64], values: &[f64], at: &dyn Fn(f64) -> MarginShock| {
            Ok(FactorBreach {
                factor,
                matters,
                monotone: monotone(values, tolerance),
                crossings: crossings(&|x| margin(at(x)), moves, values)?,
            })
        };
    let along = |places: &mut dyn Iterator<Item = usize>| -> Vec<f64> {
        places.map(|i| surface[i].maintenance_margin).collect()
    };
    let none = MarginShock::default();
    let factors = vec![
        breach(
            MarginFactor::Spot,
            grid.iter().any(|v| differ(v, &vec![v[0]; v.len()])),
            &spots,
            &grid[no_vol + no_collateral],
            &|spot| MarginShock { spot, ..none },
        )?,
        breach(
            MarginFactor::Vol,
            (width..grid.len()).any(|i| differ(&grid[i], &grid[i - width])),
            &vols,
            &along(&mut (0..vols.len()).map(|v| v * width + no_collateral)),
            &|vol| MarginShock { vol, ..none },
        )?,
        breach(
            MarginFactor::Collateral,
            (0..grid.len()).any(|i| i % width > 0 && differ(&grid[i], &grid[i - 1])),
            &collaterals,
            &along(&mut (no_vol..no_vol + width)),
            &|collateral| MarginShock { collateral, ..none },
        )?,
    ];
    Ok(LiquidationBoundary {
        maintenance_margin,
        reasons: reasons(maintenance_margin, &factors),
        factors,
        surface,
    })
}

/// Why one threshold would mislead, or nothing where it would not.
fn reasons(maintenance_margin: f64, factors: &[FactorBreach]) -> Vec<NoThreshold> {
    let mut reasons = Vec::new();
    if maintenance_margin < 0.0 {
        reasons.push(NoThreshold::AlreadyBreached);
    }
    if factors.iter().filter(|f| f.matters).count() > 1 {
        reasons.push(NoThreshold::SeveralFactors);
    }
    if factors.iter().any(|f| f.crossings.len() > 1) {
        reasons.push(NoThreshold::SeveralCrossings);
    }
    if maintenance_margin >= 0.0 && factors.iter().all(|f| f.crossings.is_empty()) {
        reasons.push(NoThreshold::NoBreach);
    }
    reasons
}

/// The place of zero, which [`ShockRange::moves`] always holds.
fn zero(moves: &[f64]) -> usize {
    moves.iter().take_while(|x| **x < 0.0).count()
}

impl BreachCrossing {
    /// Its name in a report.
    fn code(self) -> &'static str {
        if self.enters { "breach" } else { "recovery" }
    }
}

impl LiquidationBoundary {
    /// The one factor that moves the margin and the move at which it is
    /// breached, or `None` where one number would mislead.
    #[must_use]
    pub fn threshold(&self) -> Option<(MarginFactor, f64)> {
        if !self.reasons.is_empty() {
            return None;
        }
        let mut breached = self.factors.iter().filter(|f| !f.crossings.is_empty());
        breached.next().map(|f| (f.factor, f.crossings[0].shock))
    }

    /// The threshold in words, or why there is none.
    #[must_use]
    pub fn explanation(&self) -> String {
        if let Some((factor, shock)) = self.threshold() {
            return format!(
                "maintenance margin is breached once, beyond a {} move of {:.4}%",
                factor.code(),
                shock * 100.0
            );
        }
        let names = |keep: &dyn Fn(&FactorBreach) -> bool| -> String {
            let kept = self.factors.iter().filter(|f| keep(f));
            kept.map(|f| f.factor.code()).collect::<Vec<_>>().join(", ")
        };
        let reasons = self.reasons.iter().map(|reason| match reason {
            NoThreshold::AlreadyBreached => {
                "maintenance margin is breached before any move".to_owned()
            }
            NoThreshold::SeveralFactors => {
                format!(
                    "more than one factor moves the margin ({})",
                    names(&|f| f.matters)
                )
            }
            NoThreshold::SeveralCrossings => format!(
                "coverage changes more than once along {}",
                names(&|f| f.crossings.len() > 1)
            ),
            NoThreshold::NoBreach => {
                "no factor alone reaches a breach in the range searched".to_owned()
            }
        });
        format!(
            "no single threshold: {}",
            reasons.collect::<Vec<_>>().join("; ")
        )
    }

    /// One row per factor. `matters` is one where it moves the margin anywhere
    /// on the surface, `monotone` one where the margin only rises or only falls
    /// with the other two unchanged, and `crossings` counts the changes of
    /// coverage then.
    #[must_use]
    pub fn factor_records(&self) -> Records {
        let rows = &self.factors;
        let flag = |read: fn(&FactorBreach) -> bool| {
            Column::Number(rows.iter().map(|f| f64::from(u8::from(read(f)))).collect())
        };
        #[allow(clippy::cast_precision_loss)]
        let counts = rows.iter().map(|f| f.crossings.len() as f64).collect();
        Records::new(vec![
            (
                "factor",
                Column::Text(rows.iter().map(|f| f.factor.code().to_owned()).collect()),
            ),
            ("matters", flag(|f| f.matters)),
            ("monotone", flag(|f| f.monotone)),
            ("crossings", Column::Number(counts)),
        ])
    }

    /// Every change of coverage along one factor, with the other two unchanged.
    /// `shock` is the last move that leaves the account covered. Moving further
    /// from zero, a `breach` is entered or a `recovery` leaves one.
    #[must_use]
    pub fn records(&self) -> Records {
        let rows: Vec<_> = self
            .factors
            .iter()
            .flat_map(|f| f.crossings.iter().map(move |c| (f.factor, c)))
            .collect();
        Records::new(vec![
            (
                "factor",
                Column::Text(rows.iter().map(|(f, _)| f.code().to_owned()).collect()),
            ),
            (
                "shock",
                Column::Number(rows.iter().map(|(_, c)| c.shock).collect()),
            ),
            (
                "crossing",
                Column::Text(rows.iter().map(|(_, c)| c.code().to_owned()).collect()),
            ),
        ])
    }

    /// The breach surface: one row per change of coverage along spot, at each
    /// move of volatility and collateral. `maintenance_margin` is with spot
    /// unchanged. Where coverage never changes there is one row, with
    /// `spot_shock` `nan` and `crossing` blank.
    #[must_use]
    pub fn surface_records(&self) -> Records {
        let mut rows: Vec<(&SurfacePoint, Option<&BreachCrossing>)> = Vec::new();
        for point in &self.surface {
            if point.crossings.is_empty() {
                rows.push((point, None));
            }
            rows.extend(point.crossings.iter().map(|c| (point, Some(c))));
        }
        let value = |read: fn(&SurfacePoint) -> f64| {
            Column::Number(rows.iter().map(|(p, _)| read(p)).collect())
        };
        Records::new(vec![
            ("vol_shock", value(|p| p.vol_shock)),
            ("collateral_shock", value(|p| p.collateral_shock)),
            ("maintenance_margin", value(|p| p.maintenance_margin)),
            (
                "spot_shock",
                Column::Number(
                    rows.iter()
                        .map(|(_, c)| c.map_or(f64::NAN, |c| c.shock))
                        .collect(),
                ),
            ),
            (
                "crossing",
                Column::Text(
                    rows.iter()
                        .map(|(_, c)| c.map_or_else(String::new, |c| c.code().to_owned()))
                        .collect(),
                ),
            ),
        ])
    }
}

/// Closes part of the positions named at the prices in `account`, takes
/// slippage and fees from cash, and margins what is left at `as_of`.
///
/// An option is closed at its value and a perpetual at its mark price, whose
/// unsettled P&L is paid in the same proportion. Slippage is that of
/// [`closeout_cost`](super::portfolio_margin::closeout_cost) for the part
/// closed. To close out after a move, pass the account
/// [`shocked`](MarginedAccount::shocked).
///
/// # Errors
///
/// [`PortfolioMarginError`] as for [`standard_margin`] or [`portfolio_margin`],
/// for a name that is not exactly one option or perpetual of its underlying, a
/// position closed twice, a fraction outside zero to one, a negative fee, and an
/// underlying closed with no slippage assumption.
// Limitation: marks do not move with the closeout beyond the slippage, and
// collateral is not sold. It matters where the position is large for its market
// or where the shortfall is met by selling collateral.
pub fn partial_closeout(
    account: &MarginedAccount,
    closes: &[PartialClose],
    terms: &CloseoutTerms,
    as_of: Timestamp,
) -> Result<PartialCloseout, PortfolioMarginError> {
    not_negative("perpetual_fee", terms.perpetual_fee)?;
    not_negative("option_fee", terms.option_fee)?;
    for a in &terms.assumptions {
        a.check()?;
        let known = account.underlyings().contains(&a.underlying.as_str());
        let all = terms.assumptions.iter().map(|a| &a.underlying);
        check_named(&a.underlying, known, all)?;
    }
    let before = account.without_orders().read(as_of)?;
    let mut residual = account.clone();
    let mut closed = Vec::with_capacity(closes.len());
    for (i, close) in closes.iter().enumerate() {
        let within = close.fraction > 0.0 && close.fraction <= 1.0;
        number("fraction", close.fraction, within)?;
        let same = |c: &PartialClose| c.underlying == close.underlying && c.label == close.label;
        if closes[..i].iter().any(same) {
            return Err(PortfolioMarginError::DuplicateUnderlying {
                underlying: close.label.clone(),
            });
        }
        let mut assumptions = terms.assumptions.iter();
        let assumed = assumptions
            .find(|a| a.underlying == close.underlying)
            .ok_or_else(|| PortfolioMarginError::NoCloseoutAssumption {
                underlying: close.underlying.clone(),
            })?;
        let (slice, spot) = residual.take(close)?;
        let (quantity, size, proceeds, slippage, fee) = match &slice {
            Slice::Option(o) => {
                let value = o.value(o.forward, o.vol, o.contract.expiry_years(as_of));
                let cost = assumed.option_cost(o, as_of);
                (o.quantity, o.size(), value, cost, terms.option_fee)
            }
            Slice::Perpetual(p) => {
                let cost = assumed.perpetual_cost(p);
                (p.quantity, p.size(), p.unsettled, cost, terms.perpetual_fee)
            }
        };
        let fee = -(size * spot).abs() * fee;
        residual.pay(proceeds + slippage + fee);
        closed.push(ClosedPosition {
            underlying: close.underlying.clone(),
            label: close.label.clone(),
            quantity,
            // Adding zero turns a negative zero into zero.
            proceeds: proceeds + 0.0,
            slippage: slippage + 0.0,
            fee: fee + 0.0,
        });
    }
    let after = residual.without_orders().read(as_of)?;
    Ok(PartialCloseout {
        margin_before: before.margin,
        margin_after: after.margin,
        value_before: before.value,
        value_after: after.value,
        closed,
        residual,
    })
}

impl PartialCloseout {
    /// Slippage and fees together, zero or negative.
    #[must_use]
    pub fn cost(&self) -> f64 {
        self.closed.iter().map(|c| c.slippage + c.fee).sum()
    }

    /// The fall in the maintenance requirement, negative where closing raised
    /// it. The margin moves by this and [`cost`](Self::cost) together.
    #[must_use]
    pub fn requirement_released(&self) -> f64 {
        (self.value_before - self.margin_before) - (self.value_after - self.margin_after)
    }

    /// Whether what is left is covered.
    #[must_use]
    pub fn outcome(&self) -> CloseoutOutcome {
        match (self.margin_before >= 0.0, self.margin_after >= 0.0) {
            (true, true) => CloseoutOutcome::StillCovered,
            (false, true) => CloseoutOutcome::Restored,
            (_, false) if self.margin_after < self.margin_before => CloseoutOutcome::Worsened,
            (_, false) => CloseoutOutcome::StillBreached,
        }
    }

    /// The outcome in words, with what the close released and cost.
    #[must_use]
    pub fn explanation(&self) -> String {
        let outcome = match self.outcome() {
            CloseoutOutcome::StillCovered => "the account was covered and still is",
            CloseoutOutcome::Restored => "coverage is restored",
            CloseoutOutcome::StillBreached => "coverage is not restored",
            CloseoutOutcome::Worsened => "the close leaves a larger shortfall",
        };
        let released = self.requirement_released();
        let requirement = if released >= 0.0 { "releases" } else { "adds" };
        format!(
            "{outcome}: closing {requirement} {:.2} of requirement and costs {:.2}, which moves \
             maintenance margin from {:.2} to {:.2}",
            released.abs(),
            self.cost().abs(),
            self.margin_before,
            self.margin_after
        )
    }

    /// One row per position closed.
    #[must_use]
    pub fn records(&self) -> Records {
        let rows = &self.closed;
        let text = |read: fn(&ClosedPosition) -> &str| {
            Column::Text(rows.iter().map(|r| read(r).to_owned()).collect())
        };
        let value =
            |read: fn(&ClosedPosition) -> f64| Column::Number(rows.iter().map(read).collect());
        Records::new(vec![
            ("underlying", text(|r| &r.underlying)),
            ("position", text(|r| &r.label)),
            ("quantity", value(|r| r.quantity)),
            ("proceeds", value(|r| r.proceeds)),
            ("slippage", value(|r| r.slippage)),
            ("fee", value(|r| r.fee)),
        ])
    }
}
