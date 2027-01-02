//! What a listed volatility surface says: an option's model value and
//! sensitivities at an instant, and the surface's tables.

use jiff::Timestamp;

use crate::core::scalar::Scalar;
use crate::instruments::listed_option::{ListedOption, OptionMarket};
use crate::market::frame::{Column, Records};
use crate::marketdata::listed_vol::{
    ListedVolArbitrage, ListedVolError, ListedVolSurface, SmileDynamics, positive_finite,
    years_between,
};
use crate::qad::{FirstOrderForward, SecondOrderForward};

/// Days in the year that theta is a day of.
const YEAR_DAYS: f64 = 365.0;

/// An option's value and sensitivities, per unit of the underlying, in the
/// quote asset.
///
/// `delta` and `gamma` are against the forward for the option's expiry, with
/// the volatility moving as the [`SmileDynamics`] say. A forward proportional
/// to spot turns them into spot Greeks: multiply `delta` by `forward / spot`
/// and `gamma` by its square.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ListedOptionGreeks {
    /// The market the option was valued on.
    pub market: OptionMarket,
    /// The discounted Black-76 value.
    pub price: f64,
    /// The change in value per unit move of the forward.
    pub delta: f64,
    /// The change in `delta` per unit move of the forward.
    pub gamma: f64,
    /// The change in value per unit of volatility: divide by 100 for a point.
    pub vega: f64,
    /// The rate the value changes as time passes, per day, with the forward,
    /// volatility and zero rate held. Within the last day it can exceed the
    /// value left.
    pub theta: f64,
    /// The change in value per unit of the zero rate to expiry, with the
    /// forward held: divide by 10,000 for a basis point.
    pub rho: f64,
}

impl ListedVolSurface {
    /// The market `option` is valued on at `at`: its expiry's forward, the
    /// volatility at its strike, and the discount factor from `at`.
    ///
    /// The volatility, forward and zero rate are held from the surface's time.
    ///
    /// # Errors
    ///
    /// [`ListedVolError`] for an option on another underlying or in another
    /// quote asset, an `at` before the surface's time or after expiry, or an
    /// expiry not after the surface's time.
    pub fn option_market(
        &self,
        option: &ListedOption,
        at: Timestamp,
    ) -> Result<OptionMarket, ListedVolError> {
        let terms = option.terms();
        if terms.underlying != self.underlying() || terms.quote != self.quote() {
            return Err(ListedVolError::WrongContract {
                surface: format!("{}/{}", self.underlying(), self.quote()),
                option: format!("{}/{}", terms.underlying, terms.quote),
            });
        }
        if at < self.time() {
            return Err(ListedVolError::BeforeObservation {
                observed: self.time(),
                at,
            });
        }
        if at > terms.expiry {
            return Err(ListedVolError::Expired {
                expiry: terms.expiry,
                at,
            });
        }
        Ok(OptionMarket {
            time: at,
            forward: self.forward(terms.expiry)?,
            vol: self.vol(terms.strike, terms.expiry)?,
            discount: (-self.zero_rate(terms.expiry)? * years_between(at, terms.expiry)).exp(),
        })
    }

    /// The value and sensitivities of `option` at `at`, by automatic
    /// differentiation.
    ///
    /// At expiry the value is intrinsic, `delta` is zero or one signed unit,
    /// and the rest are zero. A strike equal to the forward has `delta` zero
    /// there.
    ///
    /// # Errors
    ///
    /// As [`option_market`](Self::option_market).
    pub fn greeks(
        &self,
        option: &ListedOption,
        at: Timestamp,
        dynamics: SmileDynamics,
    ) -> Result<ListedOptionGreeks, ListedVolError> {
        let market = self.option_market(option, at)?;
        let terms = option.terms();
        let years = option.expiry_years(at);
        if years <= 0.0 {
            let intrinsic = (terms.kind.sign() * (market.forward - terms.strike)).max(0.0);
            return Ok(ListedOptionGreeks {
                market,
                price: intrinsic,
                delta: if intrinsic > 0.0 {
                    terms.kind.sign()
                } else {
                    0.0
                },
                gamma: 0.0,
                vega: 0.0,
                theta: 0.0,
                rho: 0.0,
            });
        }
        let forward = SecondOrderForward::variable(market.forward);
        let vol = match dynamics {
            SmileDynamics::StickyStrike => SecondOrderForward::constant(market.vol),
            SmileDynamics::StickyDelta => {
                self.vol_in(terms.expiry, -(forward / terms.strike).ln())?
            }
        };
        let moved = option.undiscounted(forward, vol, SecondOrderForward::constant(years));
        let lifted = FirstOrderForward::variable;
        let fixed = FirstOrderForward::constant;
        let by_vol = option.undiscounted(fixed(market.forward), lifted(market.vol), fixed(years));
        let rate = self.zero_rate(terms.expiry)?;
        let left = lifted(years);
        let by_time = discounted(
            option.undiscounted(fixed(market.forward), fixed(market.vol), left),
            rate,
            left,
        );
        Ok(ListedOptionGreeks {
            market,
            price: market.discount * moved.value(),
            delta: market.discount * moved.first_derivative(),
            gamma: market.discount * moved.second_derivative(),
            vega: market.discount * by_vol.first_derivative(),
            theta: -by_time.first_derivative() / YEAR_DAYS,
            rho: -years * market.discount * moved.value(),
        })
    }

    /// One row per listed expiry, at the strike equal to the forward. Times are
    /// RFC 3339 text in UTC. `forward_vol` covers the time since the expiry
    /// before, or since the surface's time, and is `nan` where total variance
    /// falls.
    #[must_use]
    pub fn term_structure(&self) -> Records {
        let years: Vec<f64> = self
            .slices()
            .iter()
            .map(|s| years_between(self.time(), s.expiry))
            .collect();
        let variances: Vec<f64> = self
            .slices()
            .iter()
            .map(|s| s.svi.total_variance(0.0) * self.rolled(s))
            .collect();
        let since = |values: &[f64], i: usize| values[i] - if i == 0 { 0.0 } else { values[i - 1] };
        let every = || 0..self.slices().len();
        Records::new(vec![
            (
                "expiry",
                times(self.slices().iter().map(|s| Some(s.expiry))),
            ),
            ("expiry_years", Column::Number(years.clone())),
            (
                "forward",
                Column::Number(self.slices().iter().map(|s| s.forward).collect()),
            ),
            (
                "atm_vol",
                Column::Number(every().map(|i| (variances[i] / years[i]).sqrt()).collect()),
            ),
            ("total_variance", Column::Number(variances.clone())),
            (
                "forward_vol",
                Column::Number(
                    every()
                        .map(|i| (since(&variances, i) / since(&years, i)).sqrt())
                        .collect(),
                ),
            ),
        ])
    }

    /// One row per expiry and strike, listed or not: the lines of a smile chart
    /// or the grid of a surface chart. With no `strikes`, each expiry gets 101
    /// of its own, evenly spaced in log-moneyness over two and a half standard
    /// deviations either side of the forward. `expiry` is RFC 3339 text in UTC
    /// and `expiry_years` counts from the surface's time.
    ///
    /// # Errors
    ///
    /// [`ListedVolError`] for a strike that is not positive and finite, or an
    /// expiry not after the surface's time.
    pub fn vol_records(
        &self,
        strikes: Option<&[f64]>,
        expiries: &[Timestamp],
    ) -> Result<Records, ListedVolError> {
        if let Some(strikes) = strikes {
            for &strike in strikes {
                positive_finite("strike", strike, strike > 0.0)?;
            }
        }
        let rows = expiries.len() * strikes.map_or(101, <[f64]>::len);
        let mut when = Vec::with_capacity(rows);
        let mut columns: [Vec<f64>; 5] = std::array::from_fn(|_| Vec::with_capacity(rows));
        for &expiry in expiries {
            let (years, forward) = (self.years_to(expiry), self.forward(expiry)?);
            let smiles = self.smiles_at(expiry)?;
            let variance = |k: f64| -> f64 {
                let parts = smiles.iter().map(|(svi, x)| svi.total_variance(k) * x);
                parts.sum()
            };
            let mut add = |strike: f64, k: f64| {
                when.push(Some(expiry));
                let row = [years, forward, strike, k, (variance(k) / years).sqrt()];
                for (column, value) in columns.iter_mut().zip(row) {
                    column.push(value);
                }
            };
            if let Some(strikes) = strikes {
                for &strike in strikes {
                    add(strike, (strike / forward).ln());
                }
            } else {
                let step = variance(0.0).sqrt() / 20.0;
                for i in -50..=50 {
                    let k = step * f64::from(i);
                    add(forward * k.exp(), k);
                }
            }
        }
        let [years, forwards, at, k, vols] = columns;
        Ok(Records::new(vec![
            ("expiry", times(when.into_iter())),
            ("expiry_years", Column::Number(years)),
            ("forward", Column::Number(forwards)),
            ("strike", Column::Number(at)),
            ("log_moneyness", Column::Number(k)),
            ("vol", Column::Number(vols)),
        ]))
    }

    /// [`arbitrage`](Self::arbitrage) as a table, times as RFC 3339 text in
    /// UTC. `earlier_expiry` is empty unless the failure is a calendar one.
    #[must_use]
    pub fn arbitrage_records(&self) -> Records {
        Records::new(arbitrage_columns(&self.arbitrage()))
    }
}

/// `value` discounted at `rate` over `years`.
fn discounted<R: Scalar>(value: R, rate: f64, years: R) -> R {
    value * (years * -rate).exponential()
}

/// Times as RFC 3339 text in UTC, an absent one empty.
pub(crate) fn times(values: impl Iterator<Item = Option<Timestamp>>) -> Column {
    Column::Text(
        values
            .map(|t| t.map_or_else(String::new, |t| t.to_string()))
            .collect(),
    )
}

/// The columns of an arbitrage table.
pub(crate) fn arbitrage_columns(found: &[ListedVolArbitrage]) -> Vec<(&'static str, Column)> {
    let number =
        |read: fn(&ListedVolArbitrage) -> f64| Column::Number(found.iter().map(read).collect());
    vec![
        (
            "kind",
            Column::Text(found.iter().map(|f| f.kind.to_string()).collect()),
        ),
        ("expiry", times(found.iter().map(|f| Some(f.expiry)))),
        (
            "earlier_expiry",
            times(found.iter().map(|f| f.earlier_expiry)),
        ),
        ("strike", number(|f| f.strike)),
        ("log_moneyness", number(|f| f.log_moneyness)),
        ("amount", number(|f| f.amount)),
    ]
}
