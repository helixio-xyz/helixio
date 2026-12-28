//! Standard margin: each position charged on its own, with offsets only
//! between options of one expiry.
//!
//! The rules come from the caller, who holds the venue's settings in force on
//! the date. Nothing here names a venue.
//!
//! # Which rules apply
//!
//! A [`RiskUniverse`] has one cash asset and one or more [`MarginManager`]s. An
//! account names its manager, and that settles the cash asset, the markets it
//! may hold and the collateral that counts. An asset the manager does not list
//! earns nothing.
//!
//! # The two figures
//!
//! Margin is net, so it is positive while the account is covered. Cash counts
//! in full, collateral less a haircut, and perpetual P&L as it stands. Against
//! them go:
//!
//! - a perpetual's net size, at a decimal of spot;
//! - a short option's value and a charge on spot or strike. A long option
//!   earns nothing;
//! - per expiry, the lower of those charges summed and the most the options
//!   can lose at expiry, with an addition for calls sold and not covered.
//!
//! # Initial margin only
//!
//! A cash asset below its peg, a feed of low confidence and open orders add to
//! the initial requirement alone. Each has rows or a figure of its own.
//!
//! # Open orders
//!
//! The reserve is the most that initial margin can fall if some of the orders
//! fill in full and the rest do not, each at its limit price. It is found
//! exactly, over every combination.

use jiff::Timestamp;

use super::portfolio_margin::{
    AccountMarginRules, MarginOption, MarginPerpetual, MarginRate, Outcome, PortfolioMarginError,
    confidence, not_negative, number, positive, rate,
};
use crate::market::frame::{Column, Records};
use crate::models::analytic::OptionKind;

/// The most open orders on options of one expiry. Every combination is tried.
const MAX_OPTION_ORDERS: usize = 16;

/// The charge on a short option, before its value.
///
/// With `otm` how far the option is out of the money, a call's initial charge
/// is `max(call_spot.initial × spot − otm, call_floor × spot)` and a put's is
/// `max(put_spot.initial × spot − otm, put_strike.initial × strike)`. The
/// maintenance charge is `call_spot.maintenance × spot` for a call, and for a
/// put the lower of `put_spot.maintenance × spot` and
/// `put_strike.maintenance × strike`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShortOptionRules {
    /// The charge on a call, as a decimal of spot.
    pub call_spot: MarginRate,
    /// The least initial charge on a call, as a decimal of spot.
    pub call_floor: f64,
    /// The charge on a put, as a decimal of spot.
    pub put_spot: MarginRate,
    /// The charge on a put, as a decimal of strike.
    pub put_strike: MarginRate,
    /// The charge on each call sold beyond those bought in one expiry, as a
    /// decimal of the forward, where the expiry is margined on its payoff.
    pub uncovered_call: MarginRate,
}

/// What one market is charged. A kind of contract with no rules is not listed.
#[derive(Clone, Debug, PartialEq)]
pub struct StandardMarketRules {
    /// The underlying.
    pub underlying: String,
    /// The charge on a perpetual's size, as a decimal of spot.
    pub perpetual_rate: Option<MarginRate>,
    /// The charge on short options.
    pub short_options: Option<ShortOptionRules>,
}

/// An asset that counts as collateral.
#[derive(Clone, Debug, PartialEq)]
pub struct CollateralRule {
    /// The asset.
    pub asset: String,
    /// The part of the value not credited when held.
    pub haircut: MarginRate,
    /// The part of the value charged on top of it when borrowed, or `None`
    /// where it cannot be.
    pub borrow_haircut: Option<MarginRate>,
}

/// The standard margin rules of one manager.
#[derive(Clone, Debug, PartialEq)]
pub struct StandardMarginRules {
    /// The markets it lists.
    pub markets: Vec<StandardMarketRules>,
    /// The assets that count as collateral, other than the cash asset.
    pub collateral: Vec<CollateralRule>,
    /// The charges for low confidence and a cash asset below its peg.
    pub contingency: AccountMarginRules,
}

/// One way of margining an account within a [`RiskUniverse`].
#[derive(Clone, Debug, PartialEq)]
pub struct MarginManager {
    /// Its id, which no other manager in any universe shares.
    pub id: String,
    /// Its rules, or `None` where it margins another way, such as by portfolio.
    pub rules: Option<StandardMarginRules>,
}

/// Markets and collateral kept apart from every other universe's.
#[derive(Clone, Debug, PartialEq)]
pub struct RiskUniverse {
    /// Its name.
    pub name: String,
    /// The cash asset.
    pub settlement: String,
    /// Its managers.
    pub managers: Vec<MarginManager>,
}

/// A balance of an asset other than the cash asset.
#[derive(Clone, Debug, PartialEq)]
pub struct CollateralBalance {
    /// The asset.
    pub asset: String,
    /// Units held, negative when borrowed.
    pub quantity: f64,
    /// The price of one unit, in the cash asset.
    pub price: f64,
    /// The confidence, zero to one, of its price feed.
    pub confidence: f64,
}

/// What an open order trades. Its quantity is the order's, positive to buy.
#[derive(Clone, Debug, PartialEq)]
pub enum OrderedPosition {
    /// An option.
    Option(MarginOption),
    /// A perpetual. It has nothing unsettled.
    Perpetual(MarginPerpetual),
}

/// An open limit order, as the part not yet filled.
#[derive(Clone, Debug, PartialEq)]
pub struct OpenOrder {
    /// What it trades, and how much.
    pub position: OrderedPosition,
    /// The limit price of one unit of the underlying.
    pub price: f64,
}

/// The positions and open orders on one underlying.
#[derive(Clone, Debug, PartialEq)]
pub struct StandardMarket {
    /// The underlying every contract in it names.
    pub underlying: String,
    /// The spot price every charge is on.
    pub spot: f64,
    /// The confidence, zero to one, of the spot feed.
    pub spot_confidence: f64,
    /// The confidence, zero to one, of the perpetual feed.
    pub perpetual_confidence: f64,
    /// The options held. Lines of one contract net.
    pub options: Vec<MarginOption>,
    /// The perpetuals held. They net.
    pub perpetuals: Vec<MarginPerpetual>,
    /// The open orders.
    pub orders: Vec<OpenOrder>,
}

/// An account under one manager.
#[derive(Clone, Debug, PartialEq)]
pub struct StandardMarginAccount {
    /// The id of its manager.
    pub manager: String,
    /// The balance of the universe's cash asset, negative when borrowed.
    pub cash: f64,
    /// The price of the cash asset, one at its peg.
    pub cash_price: f64,
    /// Everything else held or borrowed.
    pub collateral: Vec<CollateralBalance>,
    /// One market per underlying.
    pub markets: Vec<StandardMarket>,
}

/// One addend of the two margin figures.
#[derive(Clone, Debug, PartialEq)]
pub struct StandardContribution {
    /// The market, or `None` for the whole account.
    pub underlying: Option<String>,
    /// What it is.
    pub item: &'static str,
    /// The position, asset or expiry it is for.
    pub position: String,
    /// What it adds to initial margin.
    pub initial: f64,
    /// What it adds to maintenance margin.
    pub maintenance: f64,
}

/// One open order's part in the reserve.
#[derive(Clone, Debug, PartialEq)]
pub struct OrderReserve {
    /// The market.
    pub underlying: String,
    /// The caller's name for the order.
    pub label: String,
    /// Units of the underlying, positive to buy.
    pub size: f64,
    /// The limit price.
    pub price: f64,
    /// Whether it fills in the combination that costs the most.
    pub fills: bool,
}

/// The room left to trade a perpetual.
#[derive(Clone, Debug, PartialEq)]
pub struct PerpetualCapacity {
    /// The market.
    pub underlying: String,
    /// Units that can still be bought.
    pub buy: f64,
    /// Units that can still be sold.
    pub sell: f64,
}

/// The standard margin of an account at one time.
#[derive(Clone, Debug, PartialEq)]
pub struct StandardMargin {
    /// The risk universe the account's manager belongs to.
    pub universe: String,
    /// The asset every amount is in.
    pub settlement: String,
    /// The value of the account before any haircut or requirement.
    pub mark_to_market: f64,
    /// What is left after the initial requirement, before open orders.
    pub initial_margin: f64,
    /// What is left after the maintenance requirement.
    pub maintenance_margin: f64,
    /// What open orders take from initial margin, zero or negative.
    pub open_orders_margin: f64,
    /// Net perpetuals and options, long and short alike, at spot.
    pub gross_notional: f64,
    /// The addends, which sum to the two margin figures.
    pub contributions: Vec<StandardContribution>,
    /// Every open order.
    pub orders: Vec<OrderReserve>,
    /// The room left in each market that lists a perpetual.
    pub capacities: Vec<PerpetualCapacity>,
}

impl StandardMarketRules {
    fn check(&self) -> Outcome<()> {
        if let Some(r) = self.perpetual_rate {
            rate("perpetual_rate", r)?;
        }
        if let Some(r) = &self.short_options {
            rate("call_spot", r.call_spot)?;
            not_negative("call_floor", r.call_floor)?;
            rate("put_spot", r.put_spot)?;
            rate("put_strike", r.put_strike)?;
            rate("uncovered_call", r.uncovered_call)?;
        }
        Ok(())
    }
}

impl StandardMarginRules {
    fn check(&self) -> Outcome<()> {
        self.contingency.check()?;
        unique(self.markets.iter().map(|m| &m.underlying))?;
        unique(self.collateral.iter().map(|c| &c.asset))?;
        for market in &self.markets {
            market.check()?;
        }
        for rule in &self.collateral {
            confidence("haircut", rule.haircut.initial)?;
            confidence("haircut", rule.haircut.maintenance)?;
            if let Some(r) = rule.borrow_haircut {
                rate("borrow_haircut", r)?;
            }
        }
        Ok(())
    }

    /// The charge, as a decimal of value, for a feed of this confidence.
    fn oracle_rate(&self, confidence: f64) -> f64 {
        if confidence <= self.contingency.confidence_threshold {
            self.contingency.confidence_scale * (1.0 - confidence)
        } else {
            0.0
        }
    }
}

fn unique<'a>(names: impl Iterator<Item = &'a String>) -> Outcome<()> {
    let names: Vec<_> = names.collect();
    for (i, name) in names.iter().enumerate() {
        if names[..i].contains(name) {
            return Err(PortfolioMarginError::DuplicateUnderlying {
                underlying: (*name).clone(),
            });
        }
    }
    Ok(())
}

/// The universe and manager with the id `manager`.
///
/// # Errors
///
/// [`PortfolioMarginError::UnknownManager`] unless exactly one has it.
pub fn resolve_margin_manager<'a>(
    universes: &'a [RiskUniverse],
    manager: &str,
) -> Result<(&'a RiskUniverse, &'a MarginManager), PortfolioMarginError> {
    let mut found = universes
        .iter()
        .flat_map(|u| u.managers.iter().map(move |m| (u, m)))
        .filter(|(_, m)| m.id == manager);
    match (found.next(), found.next()) {
        (Some(one), None) => Ok(one),
        _ => Err(PortfolioMarginError::UnknownManager {
            manager: manager.to_owned(),
        }),
    }
}

/// One option contract of an expiry, held or ordered, per unit of the
/// underlying.
struct Contract<'a> {
    option: &'a MarginOption,
    /// Net units held, positive for long.
    held: f64,
    mark: f64,
    charge: MarginRate,
    depeg: f64,
    low_confidence: f64,
}

/// The contracts of one expiry, and the orders on them as a contract, a size, a
/// price and a place in the market's orders.
struct ExpiryBook<'a> {
    at: Timestamp,
    contracts: Vec<Contract<'a>>,
    orders: Vec<(usize, f64, f64, usize)>,
}

/// An expiry's margin at some sizes, before the two contingencies.
struct ExpiryMargin {
    isolated: MarginRate,
    margin: MarginRate,
}

/// Two sizes summed, and exactly zero where only rounding is left. A strike
/// counts however small the size at it, so a residue would not be harmless.
fn net(a: f64, b: f64) -> f64 {
    let sum = a + b;
    if sum.abs() <= 1e-12 * (a.abs() + b.abs()) {
        0.0
    } else {
        sum
    }
}

impl Contract<'_> {
    fn payoff(&self, price: f64) -> f64 {
        let terms = self.option.contract.terms();
        match terms.kind {
            OptionKind::Call => (price - terms.strike).max(0.0),
            OptionKind::Put => (terms.strike - price).max(0.0),
        }
    }
}

impl ExpiryBook<'_> {
    fn margin(&self, sizes: &[f64], rules: &ShortOptionRules) -> ExpiryMargin {
        let mut isolated = MarginRate {
            initial: 0.0,
            maintenance: 0.0,
        };
        let mut calls = 0.0;
        for (c, &size) in self.contracts.iter().zip(sizes) {
            isolated.initial += size.min(0.0) * (c.mark + c.charge.initial);
            isolated.maintenance += size.min(0.0) * (c.mark + c.charge.maintenance);
            if c.option.contract.terms().kind == OptionKind::Call {
                calls += size;
            }
        }
        let payoff = |price: f64| -> f64 {
            let legs = self.contracts.iter().zip(sizes);
            legs.map(|(c, size)| size * c.payoff(price)).sum()
        };
        // The payoff bends only at the strike of an option held, and above the
        // last one the charge on uncovered calls stands in for it. The strike of
        // an order not filled, or of lines that net to nothing, is not read.
        let lowest = self
            .contracts
            .iter()
            .zip(sizes)
            .filter(|(_, size)| **size != 0.0)
            .map(|(c, _)| payoff(c.option.contract.terms().strike))
            .fold(payoff(0.0).min(0.0), f64::min);
        let uncovered = calls.min(0.0) * self.contracts.first().map_or(0.0, |c| c.option.forward);
        let best = |isolated: f64, rate: f64| isolated.max(lowest + uncovered * rate);
        ExpiryMargin {
            margin: MarginRate {
                initial: best(isolated.initial, rules.uncovered_call.initial),
                maintenance: best(isolated.maintenance, rules.uncovered_call.maintenance),
            },
            isolated,
        }
    }

    /// Everything these options add to initial margin at some sizes.
    fn initial(&self, sizes: &[f64], rules: &ShortOptionRules) -> f64 {
        let contingencies = self.contracts.iter().zip(sizes);
        self.margin(sizes, rules).margin.initial
            + contingencies
                .map(|(c, size)| size.min(0.0) * (c.depeg + c.low_confidence))
                .sum::<f64>()
    }

    fn held(&self) -> Vec<f64> {
        self.contracts.iter().map(|c| c.held).collect()
    }

    /// The most that fills can take from initial margin, and the orders that
    /// do.
    fn reserve(&self, rules: &ShortOptionRules) -> Outcome<(f64, Vec<usize>)> {
        if self.orders.len() > MAX_OPTION_ORDERS {
            return Err(PortfolioMarginError::TooManyOrders {
                expiry: self.at,
                limit: MAX_OPTION_ORDERS,
            });
        }
        let held = self.held();
        let before = self.initial(&held, rules);
        let mut worst = (0.0, 0_u32);
        let mut sizes = held.clone();
        for fills in 1..1_u32 << self.orders.len() {
            sizes.copy_from_slice(&held);
            let mut cash = 0.0;
            for (i, &(contract, size, price, _)) in self.orders.iter().enumerate() {
                if fills >> i & 1 == 1 {
                    sizes[contract] = net(sizes[contract], size);
                    cash -= size * price;
                }
            }
            let change = cash + self.initial(&sizes, rules) - before;
            if change < worst.0 {
                worst = (change, fills);
            }
        }
        let filled = self.orders.iter().enumerate();
        let filled = filled.filter(|(i, _)| worst.1 >> i & 1 == 1);
        Ok((worst.0, filled.map(|(_, order)| order.3).collect()))
    }
}

/// A market's perpetuals: the net size, what a unit takes from initial margin,
/// and what is lost to the orders that would fill as the size moves up and down.
struct PerpetualBook {
    size: f64,
    unit: f64,
    /// Each order's size, its P&L at once if filled, and its place.
    orders: Vec<(f64, f64, usize)>,
}

impl PerpetualBook {
    /// The orders that cost margin while the net size has the sign `side`, and
    /// what they cost. Margin is the lower of the two sides at every size, so
    /// each order can be taken on its own.
    fn fills(&self, side: f64) -> (f64, Vec<usize>) {
        let mut total = 0.0;
        let mut filled = Vec::new();
        for &(size, pnl, place) in &self.orders {
            let change = pnl - side * size * self.unit;
            if change < 0.0 {
                total += change;
                filled.push(place);
            }
        }
        (total, filled)
    }

    fn reserve(&self) -> (f64, Vec<usize>) {
        let before = -self.unit * self.size.abs();
        [1.0, -1.0]
            .map(|side| {
                let (cost, filled) = self.fills(side);
                (cost - side * self.size * self.unit - before, filled)
            })
            .into_iter()
            .fold((0.0, Vec::new()), |worst, next| {
                if next.0 < worst.0 { next } else { worst }
            })
    }

    /// Units that can be bought and sold with `available` left after the
    /// reserve.
    fn capacity(&self, available: f64) -> (f64, f64) {
        // What is left for the perpetuals and their orders together.
        let room = available + self.unit * self.size.abs() - self.reserve().0;
        let edge = |side: f64| {
            let left = room + self.fills(side).0;
            if self.unit > 0.0 {
                left / self.unit
            } else if left >= 0.0 {
                f64::INFINITY
            } else {
                f64::NEG_INFINITY
            }
        };
        let (highest, lowest) = (edge(1.0), -edge(-1.0));
        if highest < lowest {
            return (0.0, 0.0);
        }
        (
            (highest - self.size).max(0.0),
            (self.size - lowest).max(0.0),
        )
    }
}

/// A market read against its rules.
struct Reading<'a> {
    market: &'a StandardMarket,
    rules: &'a StandardMarketRules,
    margin_rules: &'a StandardMarginRules,
    /// The peg charge, as a decimal of spot.
    peg: f64,
    as_of: Timestamp,
}

impl<'a> Reading<'a> {
    fn check(&self, settlement: &str, manager: &str) -> Outcome<()> {
        let market = self.market;
        positive("spot", market.spot)?;
        confidence("spot_confidence", market.spot_confidence)?;
        confidence("perpetual_confidence", market.perpetual_confidence)?;
        let not_listed = |label: &str| PortfolioMarginError::NotListed {
            name: label.to_owned(),
            manager: manager.to_owned(),
        };
        let option = |o: &MarginOption| {
            o.check(&market.underlying, settlement, self.as_of)?;
            match self.rules.short_options {
                Some(_) => Ok(()),
                None => Err(not_listed(&o.label)),
            }
        };
        let perpetual = |p: &MarginPerpetual| {
            p.check(&market.underlying, settlement)?;
            match self.rules.perpetual_rate {
                Some(_) => Ok(()),
                None => Err(not_listed(&p.label)),
            }
        };
        market.options.iter().try_for_each(option)?;
        market.perpetuals.iter().try_for_each(perpetual)?;
        for order in &market.orders {
            number("order price", order.price, true)?;
            match &order.position {
                OrderedPosition::Option(o) => option(o)?,
                OrderedPosition::Perpetual(p) => {
                    perpetual(p)?;
                    #[allow(clippy::float_cmp)]
                    let settled = p.unsettled == 0.0;
                    number("unsettled on an order", p.unsettled, settled)?;
                }
            }
        }
        Ok(())
    }

    fn contract(&self, option: &'a MarginOption, rules: &ShortOptionRules) -> Contract<'a> {
        let spot = self.market.spot;
        let terms = option.contract.terms();
        let years = option.contract.expiry_years(self.as_of);
        let charge = match terms.kind {
            OptionKind::Call => {
                let otm = (terms.strike - spot).max(0.0);
                MarginRate {
                    initial: (rules.call_spot.initial * spot - otm).max(rules.call_floor * spot),
                    maintenance: rules.call_spot.maintenance * spot,
                }
            }
            OptionKind::Put => {
                let otm = (spot - terms.strike).max(0.0);
                MarginRate {
                    initial: (rules.put_spot.initial * spot - otm)
                        .max(rules.put_strike.initial * terms.strike),
                    maintenance: (rules.put_spot.maintenance * spot)
                        .min(rules.put_strike.maintenance * terms.strike),
                }
            }
        };
        let feeds = self.market.spot_confidence.min(option.confidence);
        Contract {
            option,
            held: 0.0,
            // A negative rate is taken as zero.
            mark: option.discount.min(1.0)
                * option
                    .contract
                    .undiscounted(option.forward, option.vol, years),
            charge,
            depeg: self.peg * spot,
            low_confidence: self.margin_rules.oracle_rate(feeds) * spot,
        }
    }

    /// The options held and ordered, by expiry and then by contract.
    #[allow(clippy::float_cmp)]
    fn expiries(&self, rules: &ShortOptionRules) -> Outcome<Vec<ExpiryBook<'a>>> {
        let mut books: Vec<ExpiryBook<'a>> = Vec::new();
        let held = self.market.options.iter().map(|o| (o, None));
        let orders = self.market.orders.iter().enumerate();
        let orders = orders.filter_map(|(i, order)| match &order.position {
            OrderedPosition::Option(o) => Some((o, Some((order.price, i)))),
            OrderedPosition::Perpetual(_) => None,
        });
        for (option, order) in held.chain(orders) {
            let terms = option.contract.terms();
            let place = books.iter().position(|b| b.at == terms.expiry);
            let place = place.unwrap_or_else(|| {
                books.push(ExpiryBook {
                    at: terms.expiry,
                    contracts: Vec::new(),
                    orders: Vec::new(),
                });
                books.len() - 1
            });
            let book = &mut books[place];
            if book.contracts.first().is_some_and(|c| {
                c.option.forward != option.forward || c.option.discount != option.discount
            }) {
                return Err(PortfolioMarginError::ExpiryMismatch {
                    label: option.label.clone(),
                    expiry: terms.expiry,
                });
            }
            let same = book.contracts.iter().position(|c| {
                let other = c.option.contract.terms();
                other.strike == terms.strike && other.kind == terms.kind
            });
            let contract = if let Some(i) = same {
                let other = book.contracts[i].option;
                if other.vol != option.vol || other.confidence != option.confidence {
                    return Err(PortfolioMarginError::OptionMismatch {
                        label: option.label.clone(),
                    });
                }
                i
            } else {
                book.contracts.push(self.contract(option, rules));
                book.contracts.len() - 1
            };
            match order {
                None => {
                    let held = &mut book.contracts[contract].held;
                    *held = net(*held, option.size());
                }
                Some((price, i)) => book.orders.push((contract, option.size(), price, i)),
            }
        }
        Ok(books)
    }

    /// What a unit of perpetual is charged for low confidence.
    fn perpetual_oracle(&self) -> f64 {
        let feeds = self
            .market
            .spot_confidence
            .min(self.market.perpetual_confidence);
        self.margin_rules.oracle_rate(feeds) * self.market.spot
    }

    fn perpetual_book(&self, rate: MarginRate) -> PerpetualBook {
        let orders = self.market.orders.iter().enumerate();
        PerpetualBook {
            size: self
                .market
                .perpetuals
                .iter()
                .map(MarginPerpetual::size)
                .sum(),
            unit: (rate.initial + self.peg) * self.market.spot + self.perpetual_oracle(),
            orders: orders
                .filter_map(|(i, order)| match &order.position {
                    OrderedPosition::Perpetual(p) => {
                        Some((p.size(), p.size() * (p.price - order.price), i))
                    }
                    OrderedPosition::Option(_) => None,
                })
                .collect(),
        }
    }
}

impl OpenOrder {
    fn label_and_size(&self) -> (&str, f64) {
        match &self.position {
            OrderedPosition::Option(o) => (&o.label, o.size()),
            OrderedPosition::Perpetual(p) => (&p.label, p.size()),
        }
    }
}

/// The rows of one market or of the whole account.
struct Rows<'a> {
    underlying: Option<&'a str>,
    into: &'a mut Vec<StandardContribution>,
}

impl Rows<'_> {
    fn add(&mut self, item: &'static str, position: &str, initial: f64, maintenance: f64) {
        self.into.push(StandardContribution {
            underlying: self.underlying.map(str::to_owned),
            item,
            position: position.to_owned(),
            // Adding zero turns a negative zero into zero.
            initial: initial + 0.0,
            maintenance: maintenance + 0.0,
        });
    }

    /// A row that is not there when nothing is charged.
    fn charge(&mut self, item: &'static str, position: &str, initial: f64) {
        if initial != 0.0 {
            self.add(item, position, initial, 0.0);
        }
    }
}

/// Adds the collateral rows and returns the collateral's value.
fn collateral(
    account: &StandardMarginAccount,
    rules: &StandardMarginRules,
    rows: &mut Rows<'_>,
) -> Outcome<f64> {
    let mut total = 0.0;
    for c in &account.collateral {
        number("collateral quantity", c.quantity, true)?;
        positive("collateral price", c.price)?;
        confidence("collateral confidence", c.confidence)?;
        let value = c.quantity * c.price;
        total += value;
        let rule = rules.collateral.iter().find(|r| r.asset == c.asset);
        let factor = if value >= 0.0 {
            rule.map(|r| (1.0 - r.haircut.initial, 1.0 - r.haircut.maintenance))
        } else {
            let borrow = rule.and_then(|r| r.borrow_haircut);
            let borrow = borrow.ok_or_else(|| PortfolioMarginError::NotListed {
                name: format!("{} to borrow", c.asset),
                manager: account.manager.clone(),
            })?;
            Some((1.0 + borrow.initial, 1.0 + borrow.maintenance))
        };
        let Some((initial, maintenance)) = factor else {
            rows.add("ineligible_collateral", &c.asset, 0.0, 0.0);
            continue;
        };
        rows.add("collateral", &c.asset, value * initial, value * maintenance);
        let charge = -value.abs() * rules.oracle_rate(c.confidence);
        rows.charge("low_confidence", &c.asset, charge);
    }
    Ok(total)
}

/// Adds the rows of one expiry and returns the options' value and gross size.
fn expiry_rows(book: &ExpiryBook<'_>, rules: &ShortOptionRules, rows: &mut Rows<'_>) -> (f64, f64) {
    let (mut value, mut gross) = (0.0, 0.0);
    for c in &book.contracts {
        value += c.held * c.mark;
        gross += c.held.abs();
        if c.held < 0.0 {
            let label = &c.option.label;
            let mark = c.held * c.mark;
            rows.add("short_option_value", label, mark, mark);
            let (initial, maintenance) = (c.charge.initial, c.charge.maintenance);
            rows.add(
                "short_option",
                label,
                c.held * initial,
                c.held * maintenance,
            );
            rows.charge("depeg", label, c.held * c.depeg);
            rows.charge("low_confidence", label, c.held * c.low_confidence);
        }
    }
    let m = book.margin(&book.held(), rules);
    let initial = m.margin.initial - m.isolated.initial;
    let maintenance = m.margin.maintenance - m.isolated.maintenance;
    if initial != 0.0 || maintenance != 0.0 {
        rows.add("expiry_offset", &book.at.to_string(), initial, maintenance);
    }
    (value, gross)
}

/// Adds the rows of a market's perpetuals and returns them with their orders.
fn perpetual_rows(reading: &Reading<'_>, rate: MarginRate, rows: &mut Rows<'_>) -> PerpetualBook {
    let market = reading.market;
    let book = reading.perpetual_book(rate);
    for p in &market.perpetuals {
        rows.add("perpetual_pnl", &p.label, p.unsettled, p.unsettled);
    }
    let name = &market.underlying;
    let notional = book.size.abs() * market.spot;
    if !market.perpetuals.is_empty() {
        let (initial, maintenance) = (notional * rate.initial, notional * rate.maintenance);
        rows.add("perpetual", name, -initial, -maintenance);
    }
    rows.charge("depeg", name, -notional * reading.peg);
    let charge = -book.size.abs() * reading.perpetual_oracle();
    rows.charge("low_confidence", name, charge);
    book
}

/// The standard margin of `account` at `as_of`, from which every option's time
/// left runs. `universes` are those in force at that time.
///
/// # Errors
///
/// [`PortfolioMarginError`] for an account whose manager is not in one universe
/// or has no standard rules, a market, contract or borrowed asset the manager
/// does not list, a number outside its range, a contract in the wrong market or
/// cash asset, options that disagree on their forward, discount or volatility,
/// an option that has expired, or more than 16 orders on one expiry's options.
pub fn standard_margin(
    account: &StandardMarginAccount,
    universes: &[RiskUniverse],
    as_of: Timestamp,
) -> Result<StandardMargin, PortfolioMarginError> {
    let (universe, manager) = resolve_margin_manager(universes, &account.manager)?;
    let rules = manager
        .rules
        .as_ref()
        .ok_or_else(|| PortfolioMarginError::NotStandard {
            manager: manager.id.clone(),
        })?;
    rules.check()?;
    number("cash", account.cash, true)?;
    not_negative("cash_price", account.cash_price)?;
    unique(account.markets.iter().map(|m| &m.underlying))?;

    let mut contributions = Vec::new();
    let mut rows = Rows {
        underlying: None,
        into: &mut contributions,
    };
    rows.add("cash", &universe.settlement, account.cash, account.cash);
    let mut mark_to_market = account.cash + collateral(account, rules, &mut rows)?;
    let contingency = &rules.contingency;
    let peg = (contingency.peg_threshold - account.cash_price).max(0.0) * contingency.peg_factor;
    let (mut gross_notional, mut open_orders_margin) = (0.0, 0.0);
    let (mut orders, mut perpetual_books) = (Vec::new(), Vec::new());
    for market in &account.markets {
        let name = &market.underlying;
        let listed = rules.markets.iter().find(|m| m.underlying == *name);
        let reading = Reading {
            market,
            rules: listed.ok_or_else(|| PortfolioMarginError::NotListed {
                name: name.clone(),
                manager: manager.id.clone(),
            })?,
            margin_rules: rules,
            peg,
            as_of,
        };
        reading.check(&universe.settlement, &manager.id)?;
        let mut rows = Rows {
            underlying: Some(name),
            into: &mut contributions,
        };
        let mut filled = Vec::new();
        if let Some(rate) = reading.rules.perpetual_rate {
            let book = perpetual_rows(&reading, rate, &mut rows);
            mark_to_market += market.perpetuals.iter().map(|p| p.unsettled).sum::<f64>();
            gross_notional += book.size.abs() * market.spot;
            let (reserve, fills) = book.reserve();
            open_orders_margin += reserve;
            filled.extend(fills);
            perpetual_books.push((name, book));
        }
        if let Some(short_options) = &reading.rules.short_options {
            for book in reading.expiries(short_options)? {
                let (value, gross) = expiry_rows(&book, short_options, &mut rows);
                mark_to_market += value;
                gross_notional += gross * market.spot;
                let (reserve, fills) = book.reserve(short_options)?;
                open_orders_margin += reserve;
                filled.extend(fills);
            }
        }
        orders.extend(market.orders.iter().enumerate().map(|(i, order)| {
            let (label, size) = order.label_and_size();
            OrderReserve {
                underlying: name.clone(),
                label: label.to_owned(),
                size,
                price: order.price,
                fills: filled.contains(&i),
            }
        }));
    }
    let initial_margin: f64 = contributions.iter().map(|c| c.initial).sum();
    let available = initial_margin + open_orders_margin;
    Ok(StandardMargin {
        universe: universe.name.clone(),
        settlement: universe.settlement.clone(),
        mark_to_market,
        initial_margin,
        maintenance_margin: contributions.iter().map(|c| c.maintenance).sum(),
        open_orders_margin,
        gross_notional,
        contributions,
        orders,
        capacities: perpetual_books
            .into_iter()
            .map(|(name, book)| {
                let (buy, sell) = book.capacity(available);
                PerpetualCapacity {
                    underlying: name.clone(),
                    buy,
                    sell,
                }
            })
            .collect(),
    })
}

impl StandardMargin {
    /// Initial margin after open orders. New risk needs it to be positive.
    #[must_use]
    pub fn available_funds(&self) -> f64 {
        self.initial_margin + self.open_orders_margin
    }

    /// Gross notional over the account's value, or `None` where the account is
    /// worth nothing or less.
    #[must_use]
    pub fn leverage(&self) -> Option<f64> {
        (self.mark_to_market > 0.0).then(|| self.gross_notional / self.mark_to_market)
    }

    /// The addends, one row each, with `underlying` blank for the whole
    /// account. `initial` and `maintenance` sum to the two margin figures.
    ///
    /// `depeg` and `low_confidence` rows are there only when charged, and add
    /// to initial margin alone. An `expiry_offset` row gives back what an
    /// expiry's options are charged beyond the most they can lose.
    #[must_use]
    pub fn records(&self) -> Records {
        let rows = &self.contributions;
        let text = |read: fn(&StandardContribution) -> &str| {
            Column::Text(rows.iter().map(|r| read(r).to_owned()).collect())
        };
        let value = |read: fn(&StandardContribution) -> f64| {
            Column::Number(rows.iter().map(read).collect())
        };
        Records::new(vec![
            (
                "underlying",
                text(|r| r.underlying.as_deref().unwrap_or_default()),
            ),
            ("item", text(|r| r.item)),
            ("position", text(|r| &r.position)),
            ("initial", value(|r| r.initial)),
            ("maintenance", value(|r| r.maintenance)),
        ])
    }

    /// Every open order. `fills` is one where it fills in the combination that
    /// takes the most from initial margin, and zero where it does not.
    #[must_use]
    pub fn order_records(&self) -> Records {
        let rows = &self.orders;
        let text = |read: fn(&OrderReserve) -> &str| {
            Column::Text(rows.iter().map(|r| read(r).to_owned()).collect())
        };
        let value =
            |read: fn(&OrderReserve) -> f64| Column::Number(rows.iter().map(read).collect());
        Records::new(vec![
            ("underlying", text(|r| &r.underlying)),
            ("order", text(|r| &r.label)),
            ("size", value(|r| r.size)),
            ("price", value(|r| r.price)),
            ("fills", value(|r| f64::from(u8::from(r.fills)))),
        ])
    }

    /// Units of each perpetual that can still be bought and sold at its mark
    /// price before available funds run out, open orders and closing trades
    /// counted and fees not. Each is on its own: using one uses up the others.
    #[must_use]
    pub fn capacity_records(&self) -> Records {
        let rows = &self.capacities;
        let value =
            |read: fn(&PerpetualCapacity) -> f64| Column::Number(rows.iter().map(read).collect());
        Records::new(vec![
            (
                "underlying",
                Column::Text(rows.iter().map(|r| r.underlying.clone()).collect()),
            ),
            ("buy", value(|r| r.buy)),
            ("sell", value(|r| r.sell)),
        ])
    }
}
