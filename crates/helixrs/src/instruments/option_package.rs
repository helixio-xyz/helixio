//! Option strategies as packages of reusable legs.
//!
//! An [`OptionPackage`] is a list of [`PackageLeg`]s, each a contract and a
//! signed quantity. The package is worth the sum of its legs and nothing else,
//! and each leg keeps its own contract, so it can be priced or closed alone.
//!
//! The named constructors build common strategies on a signed quantity: a
//! negative one is the same strategy sold. They check that the options belong
//! together and in the order asked for. [`OptionPackage::new`] takes any legs,
//! including options on several underlyings, as in a dispersion trade.

use std::fmt;

use jiff::Timestamp;

use crate::instruments::listed_option::ListedOption;
use crate::instruments::perpetual::{PerpetualContract, PerpetualError};
use crate::instruments::position::PositionContract;
use crate::models::analytic::OptionKind;

/// One contract in a package and how much of it is held.
#[derive(Clone, Debug, PartialEq)]
pub struct PackageLeg {
    /// The contract.
    pub contract: PositionContract,
    /// The signed quantity in contracts, positive when bought.
    pub quantity: f64,
}

impl PackageLeg {
    /// `quantity` of `contract`.
    #[must_use]
    pub fn new(contract: impl Into<PositionContract>, quantity: f64) -> Self {
        Self {
            contract: contract.into(),
            quantity,
        }
    }

    /// The leg's signed value at `price` per unit of the underlying, in the
    /// settlement asset. A perpetual is worth its notional, as in
    /// [`explain_intraday_pnl`](crate::explain_intraday_pnl).
    #[must_use]
    pub fn value(&self, price: f64) -> f64 {
        self.contract.notional(self.quantity, price)
    }
}

/// Legs a package refuses.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum OptionPackageError {
    /// No leg is an option.
    NoOption,
    /// A quantity is zero or not finite.
    Quantity {
        /// The value given.
        value: f64,
    },
    /// A quantity the leg's perpetual refuses.
    Perpetual(PerpetualError),
    /// A perpetual leg that is not linear. A package values its legs as size
    /// times price, which an inverse or quanto perpetual does not follow.
    NonLinearPerpetual {
        /// The kind of perpetual given, such as `inverse`.
        kind: &'static str,
    },
    /// Two legs settle in different assets, which do not add up.
    MixedSettlement {
        /// The first leg's settlement asset.
        expected: String,
        /// The asset that differs.
        found: String,
    },
    /// The contracts do not make the strategy asked for.
    Strategy {
        /// The strategy.
        strategy: &'static str,
        /// What it needs.
        needs: &'static str,
    },
    /// The number of prices is not the number of legs.
    PriceCount {
        /// The number of legs.
        legs: usize,
        /// The number of prices given.
        prices: usize,
    },
}

impl fmt::Display for OptionPackageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoOption => write!(f, "a package needs at least one option"),
            Self::Quantity { value } => write!(
                f,
                "a package quantity must be finite and not zero, got {value}"
            ),
            Self::Perpetual(cause) => write!(f, "{cause}"),
            Self::NonLinearPerpetual { kind } => write!(
                f,
                "a package holds only linear perpetuals, got {kind} perpetual; valuing \
                 one in a package is not supported"
            ),
            Self::MixedSettlement { expected, found } => write!(
                f,
                "a package settles in one asset, got {expected} and {found}"
            ),
            Self::Strategy { strategy, needs } => write!(f, "a {strategy} needs {needs}"),
            Self::PriceCount { legs, prices } => {
                write!(
                    f,
                    "a package of {legs} legs needs {legs} prices, got {prices}"
                )
            }
        }
    }
}

impl std::error::Error for OptionPackageError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Perpetual(cause) => Some(cause),
            _ => None,
        }
    }
}

/// Options, with any underlying held beside them, traded together.
#[derive(Clone, Debug, PartialEq)]
pub struct OptionPackage {
    legs: Vec<PackageLeg>,
}

/// A strategy's name, to refuse contracts that do not make it.
#[derive(Clone, Copy)]
struct Strategy(&'static str);

impl Strategy {
    fn need(self, met: bool, needs: &'static str) -> Result<(), OptionPackageError> {
        if met {
            Ok(())
        } else {
            Err(OptionPackageError::Strategy {
                strategy: self.0,
                needs,
            })
        }
    }

    /// Options on one underlying, in one asset and one contract size.
    fn alike(self, options: &[&ListedOption]) -> Result<(), OptionPackageError> {
        self.need(
            options.windows(2).all(|pair| {
                let (a, b) = (pair[0].terms(), pair[1].terms());
                a.underlying == b.underlying && a.quote == b.quote && a.multiplier == b.multiplier
            }),
            "options with one underlying, quote and multiplier",
        )
    }

    fn one_expiry(self, options: &[&ListedOption]) -> Result<(), OptionPackageError> {
        self.alike(options)?;
        self.need(
            options
                .windows(2)
                .all(|pair| pair[0].terms().expiry == pair[1].terms().expiry),
            "options with one expiry",
        )
    }

    fn rising(self, options: &[&ListedOption]) -> Result<(), OptionPackageError> {
        self.need(
            options
                .windows(2)
                .all(|pair| pair[0].terms().strike < pair[1].terms().strike),
            "strikes that rise in the order given",
        )
    }

    fn put_and_call(
        self,
        put: &ListedOption,
        call: &ListedOption,
    ) -> Result<(), OptionPackageError> {
        self.need(
            put.terms().kind == OptionKind::Put && call.terms().kind == OptionKind::Call,
            "one put and one call, in the places named",
        )
    }

    /// The size of `underlying` that covers `quantity` of `option`.
    fn cover(
        self,
        underlying: &PositionContract,
        option: &ListedOption,
        quantity: f64,
    ) -> Result<f64, OptionPackageError> {
        self.need(
            underlying.option().is_none()
                && underlying.underlying() == option.terms().underlying
                && underlying.settlement() == option.terms().quote,
            "a spot or perpetual leg on the option's underlying and quote",
        )?;
        Ok(quantity * option.terms().multiplier / underlying.multiplier())
    }
}

fn same_kind(options: &[&ListedOption]) -> bool {
    options
        .windows(2)
        .all(|pair| pair[0].terms().kind == pair[1].terms().kind)
}

impl OptionPackage {
    /// A package of `legs`, in the order given.
    ///
    /// # Errors
    ///
    /// [`OptionPackageError`] without an option, for a quantity that is zero,
    /// not finite or refused by its contract, or for legs that settle in
    /// different assets.
    pub fn new(legs: Vec<PackageLeg>) -> Result<Self, OptionPackageError> {
        if !legs.iter().any(|leg| leg.contract.option().is_some()) {
            return Err(OptionPackageError::NoOption);
        }
        let expected = legs[0].contract.settlement();
        for leg in &legs {
            if !leg.quantity.is_finite() || leg.quantity == 0.0 {
                return Err(OptionPackageError::Quantity {
                    value: leg.quantity,
                });
            }
            if let PositionContract::Perpetual(contract) = &leg.contract {
                let kind = match contract {
                    PerpetualContract::Linear(_) => None,
                    PerpetualContract::Inverse(_) => Some("inverse"),
                    PerpetualContract::Quanto(_) => Some("quanto"),
                };
                if let Some(kind) = kind {
                    return Err(OptionPackageError::NonLinearPerpetual { kind });
                }
                contract
                    .check_quantity(leg.quantity)
                    .map_err(OptionPackageError::Perpetual)?;
            }
            let found = leg.contract.settlement();
            if found != expected {
                return Err(OptionPackageError::MixedSettlement {
                    expected: expected.to_owned(),
                    found: found.to_owned(),
                });
            }
        }
        Ok(Self { legs })
    }

    /// Each option with its number per package, times `quantity`.
    fn of<const N: usize>(
        legs: [(ListedOption, f64); N],
        quantity: f64,
    ) -> Result<Self, OptionPackageError> {
        Self::new(
            legs.into_iter()
                .map(|(option, ratio)| PackageLeg::new(option, ratio * quantity))
                .collect(),
        )
    }

    /// A call and a put at one strike and expiry, both bought.
    ///
    /// # Errors
    ///
    /// [`OptionPackageError`] for contracts that do not make the strategy or a
    /// quantity that is refused. So for every strategy below.
    pub fn straddle(
        call: ListedOption,
        put: ListedOption,
        quantity: f64,
    ) -> Result<Self, OptionPackageError> {
        let strategy = Strategy("straddle");
        strategy.put_and_call(&put, &call)?;
        strategy.one_expiry(&[&call, &put])?;
        strategy.need(
            call.terms().strike == put.terms().strike,
            "options with one strike",
        )?;
        Self::of([(call, 1.0), (put, 1.0)], quantity)
    }

    /// A put and a call at a higher strike, both bought, with one expiry.
    ///
    /// # Errors
    ///
    /// As [`straddle`](Self::straddle).
    pub fn strangle(
        put: ListedOption,
        call: ListedOption,
        quantity: f64,
    ) -> Result<Self, OptionPackageError> {
        let strategy = Strategy("strangle");
        strategy.put_and_call(&put, &call)?;
        strategy.one_expiry(&[&put, &call])?;
        strategy.rising(&[&put, &call])?;
        Self::of([(put, 1.0), (call, 1.0)], quantity)
    }

    /// `bought` less `sold`: two calls or two puts with one expiry and
    /// different strikes.
    ///
    /// # Errors
    ///
    /// As [`straddle`](Self::straddle).
    pub fn vertical(
        bought: ListedOption,
        sold: ListedOption,
        quantity: f64,
    ) -> Result<Self, OptionPackageError> {
        let strategy = Strategy("vertical");
        strategy.one_expiry(&[&bought, &sold])?;
        strategy.need(
            same_kind(&[&bought, &sold]) && bought.terms().strike != sold.terms().strike,
            "two calls or two puts with different strikes",
        )?;
        Self::of([(bought, 1.0), (sold, -1.0)], quantity)
    }

    /// `far` less `near`: two calls or two puts at one strike, `near` expiring
    /// first.
    ///
    /// # Errors
    ///
    /// As [`straddle`](Self::straddle).
    pub fn calendar(
        near: ListedOption,
        far: ListedOption,
        quantity: f64,
    ) -> Result<Self, OptionPackageError> {
        let strategy = Strategy("calendar");
        strategy.alike(&[&near, &far])?;
        strategy.need(
            same_kind(&[&near, &far])
                && near.terms().strike == far.terms().strike
                && near.terms().expiry < far.terms().expiry,
            "two calls or two puts at one strike, the near one expiring first",
        )?;
        Self::of([(near, -1.0), (far, 1.0)], quantity)
    }

    /// `lower` and `upper` less twice `middle`: three calls or three puts with
    /// one expiry. The wings may be of different widths.
    ///
    /// # Errors
    ///
    /// As [`straddle`](Self::straddle).
    pub fn butterfly(
        lower: ListedOption,
        middle: ListedOption,
        upper: ListedOption,
        quantity: f64,
    ) -> Result<Self, OptionPackageError> {
        let strategy = Strategy("butterfly");
        let options = [&lower, &middle, &upper];
        strategy.one_expiry(&options)?;
        strategy.rising(&options)?;
        strategy.need(same_kind(&options), "three calls or three puts")?;
        Self::of([(lower, 1.0), (middle, -2.0), (upper, 1.0)], quantity)
    }

    /// The outer strikes less the inner ones, with one expiry: four calls, four
    /// puts, or two puts below two calls (an iron condor).
    ///
    /// # Errors
    ///
    /// As [`straddle`](Self::straddle).
    pub fn condor(
        lowest: ListedOption,
        lower: ListedOption,
        upper: ListedOption,
        highest: ListedOption,
        quantity: f64,
    ) -> Result<Self, OptionPackageError> {
        let strategy = Strategy("condor");
        let options = [&lowest, &lower, &upper, &highest];
        strategy.one_expiry(&options)?;
        strategy.rising(&options)?;
        let iron = options.map(|option| option.terms().kind)
            == [
                OptionKind::Put,
                OptionKind::Put,
                OptionKind::Call,
                OptionKind::Call,
            ];
        strategy.need(
            iron || same_kind(&options),
            "four calls, four puts, or two puts below two calls",
        )?;
        Self::of(
            [(lowest, 1.0), (lower, -1.0), (upper, -1.0), (highest, 1.0)],
            quantity,
        )
    }

    /// `call` less `put`, the call at the higher strike, with one expiry.
    ///
    /// # Errors
    ///
    /// As [`straddle`](Self::straddle).
    pub fn risk_reversal(
        put: ListedOption,
        call: ListedOption,
        quantity: f64,
    ) -> Result<Self, OptionPackageError> {
        let strategy = Strategy("risk reversal");
        strategy.put_and_call(&put, &call)?;
        strategy.one_expiry(&[&put, &call])?;
        strategy.rising(&[&put, &call])?;
        Self::of([(put, -1.0), (call, 1.0)], quantity)
    }

    /// `quantity` of `call` sold against the same number of units of
    /// `underlying`, a spot pair or a perpetual, bought.
    ///
    /// # Errors
    ///
    /// As [`straddle`](Self::straddle).
    pub fn covered_call(
        underlying: impl Into<PositionContract>,
        call: ListedOption,
        quantity: f64,
    ) -> Result<Self, OptionPackageError> {
        let strategy = Strategy("covered call");
        strategy.need(call.terms().kind == OptionKind::Call, "a call")?;
        let underlying = underlying.into();
        let cover = strategy.cover(&underlying, &call, quantity)?;
        Self::new(vec![
            PackageLeg::new(underlying, cover),
            PackageLeg::new(call, -quantity),
        ])
    }

    /// `quantity` of `put` and the same number of units of `underlying`, a spot
    /// pair or a perpetual, both bought.
    ///
    /// # Errors
    ///
    /// As [`straddle`](Self::straddle).
    pub fn protective_put(
        underlying: impl Into<PositionContract>,
        put: ListedOption,
        quantity: f64,
    ) -> Result<Self, OptionPackageError> {
        let strategy = Strategy("protective put");
        strategy.need(put.terms().kind == OptionKind::Put, "a put")?;
        let underlying = underlying.into();
        let cover = strategy.cover(&underlying, &put, quantity)?;
        Self::new(vec![
            PackageLeg::new(underlying, cover),
            PackageLeg::new(put, quantity),
        ])
    }

    /// `call` less `put` at one strike and expiry, which pays the underlying
    /// less the strike.
    ///
    /// # Errors
    ///
    /// As [`straddle`](Self::straddle).
    pub fn synthetic_future(
        call: ListedOption,
        put: ListedOption,
        quantity: f64,
    ) -> Result<Self, OptionPackageError> {
        let strategy = Strategy("synthetic future");
        strategy.put_and_call(&put, &call)?;
        strategy.one_expiry(&[&call, &put])?;
        strategy.need(
            call.terms().strike == put.terms().strike,
            "options with one strike",
        )?;
        Self::of([(call, 1.0), (put, -1.0)], quantity)
    }

    /// The legs, in order.
    #[must_use]
    pub fn legs(&self) -> &[PackageLeg] {
        &self.legs
    }

    /// The asset every leg settles in.
    #[must_use]
    pub fn settlement(&self) -> &str {
        self.legs[0].contract.settlement()
    }

    /// What the legs are on, each once, in the order they first appear.
    #[must_use]
    pub fn underlyings(&self) -> Vec<&str> {
        let mut names = Vec::new();
        for leg in &self.legs {
            let name = leg.contract.underlying();
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }

    /// The sum of the legs' values at `prices`, one per leg in order, each per
    /// unit of the underlying.
    ///
    /// # Errors
    ///
    /// [`OptionPackageError::PriceCount`] unless there is one price per leg.
    pub fn value(&self, prices: &[f64]) -> Result<f64, OptionPackageError> {
        if prices.len() != self.legs.len() {
            return Err(OptionPackageError::PriceCount {
                legs: self.legs.len(),
                prices: prices.len(),
            });
        }
        Ok(self
            .legs
            .iter()
            .zip(prices)
            .map(|(leg, &price)| leg.value(price))
            .sum())
    }

    /// The last expiry of the options on `underlying`, or of the whole package
    /// where it holds none on it.
    pub(crate) fn last_expiry(&self, underlying: &str) -> Timestamp {
        let expiries = |any: bool| {
            self.legs
                .iter()
                .filter_map(|leg| leg.contract.option())
                .filter(move |option| any || option.terms().underlying == underlying)
                .map(|option| option.terms().expiry)
                .max()
        };
        expiries(false)
            .or_else(|| expiries(true))
            .expect("a package holds an option")
    }
}
