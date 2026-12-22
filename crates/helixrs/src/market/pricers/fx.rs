//! Spot conversion, FX forwards, swaps and options.

use super::common::require_annuity;
use crate::core::scalar::Scalar;
use crate::curves::discount::YieldCurve;
use crate::instruments::fx::{
    FxForward, FxOption, FxOptionDiagnostics, FxSwap, Settlement, Strike,
};
use crate::market::context::{
    Priceable, PricingError, PricingRiskFactors, PricingView, ResolvedCurve, RiskFactors,
};

// --- FxForward and FxSwap ------------------------------------------------------

/// `pair` converted today through the two curves a product resolved for its
/// currencies — `base_curve` for `pair.base`, `quote_curve` for `pair.quote`
/// — see `FxView::today_rate`. A bridge currency is refused by name: the
/// product holds no curve to carry its hop on.
pub(crate) fn today_rate_between<R: Scalar>(
    view: &PricingView<'_, R>,
    pair: crate::marketdata::fx::CurrencyPair,
    base_curve: &ResolvedCurve<'_, R>,
    quote_curve: &ResolvedCurve<'_, R>,
    product: &'static str,
) -> Result<R, PricingError> {
    view.fx.today_rate(pair, |currency, date| {
        if currency == pair.base {
            Ok(base_curve.discount(date)?)
        } else if currency == pair.quote {
            Ok(quote_curve.discount(date)?)
        } else {
            Err(PricingError::MalformedDeclaration {
                product,
                detail: format!(
                    "converting {pair} today reaches {currency}, a currency the product \
                     resolves no discount curve for"
                ),
            })
        }
    })
}

/// The terms of the covered-interest-parity forward `spot·DF_base(T)/DF_quote(T)`,
/// quote per one base: the pair converted today and the two resolved curves'
/// discount factors to the forward's value date, as `(spot, df_base, df_quote)`.
///
/// # Errors
/// [`PricingError::UnsupportedForProduct`] where the view resolved no foreign
/// discount curve, and whatever the conversion or a curve read reports.
fn cip_forward<R: Scalar>(
    view: &PricingView<'_, R>,
    forward: &FxForward,
) -> Result<(R, R, R), PricingError> {
    let foreign = view
        .foreign
        .as_ref()
        .ok_or(PricingError::UnsupportedForProduct {
            entry_point: "npv without a resolved foreign discount curve",
            product: "FxForward",
        })?;
    let pair = crate::marketdata::fx::CurrencyPair::new(forward.base, forward.quote);
    let spot = today_rate_between(view, pair, foreign, &view.disc, "FxForward")?;
    let df_base = foreign.discount(forward.value_date)?;
    let df_quote = view.disc.discount(forward.value_date)?;
    Ok((spot, df_base, df_quote))
}

impl PricingRiskFactors for FxForward {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        Ok(RiskFactors::discounted_by(&self.quote_collateral)
            .also_discounted_by(&self.base_collateral))
    }
}

impl<R: Scalar> Priceable<R> for FxForward {
    /// Value in [`currency`](crate::instruments::Product::currency): for a
    /// physical forward, the base leg converted at spot plus the quote leg,
    /// each discounted on its own curve, in the quote currency; for a
    /// cash-settled forward, the net at the fixing — published if its date
    /// has passed or has printed today, else the parity forward — paid and
    /// valued in the settlement currency.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        // Settled on or before the valuation date, as any flow paid then is.
        if self.value_date <= view.as_of {
            return Ok(R::additive_identity());
        }
        let (spot, df_base, df_quote) = cip_forward(view, self)?;
        match &self.settlement {
            Settlement::Physical => {
                Ok(df_base * spot * self.base_amount + df_quote * self.quote_amount)
            }
            Settlement::Cash { settle, .. } => {
                let fixing = settlement_fixing(self, view, spot, df_base, df_quote)?;
                if *settle == self.quote {
                    // Net in quote currency, paid on the value date.
                    Ok((fixing * self.base_amount + self.quote_amount) * df_quote)
                } else {
                    // Net in base currency, the settlement currency.
                    Ok((R::from(self.quote_amount) / fixing + self.base_amount) * df_base)
                }
            }
        }
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "FxForward",
        })
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "FxForward",
        })
    }
}

/// The fair forward rate of `forward` — the covered-interest-parity forward to
/// its value date, quote per one base: the contract rate at which it is worth
/// nothing.
///
/// # Errors
/// [`PricingError`] if the foreign curve is unresolved or a query fails.
pub fn fair_forward_rate<R: Scalar>(
    forward: &FxForward,
    view: &PricingView<'_, R>,
) -> Result<R, PricingError> {
    let (spot, df_base, df_quote) = cip_forward(view, forward)?;
    Ok(spot * df_base / df_quote)
}

/// The rate a cash-settled forward nets at, quote units per one base unit:
/// the published fixing once its date has passed or it has printed today,
/// else the parity forward `spot · DF_base / DF_quote`, which a physical
/// forward always reads.
fn settlement_fixing<R: Scalar>(
    forward: &FxForward,
    view: &PricingView<'_, R>,
    spot: R,
    df_base: R,
    df_quote: R,
) -> Result<R, PricingError> {
    let parity = spot * df_base / df_quote;
    let Settlement::Cash {
        index, fixing_date, ..
    } = &forward.settlement
    else {
        return Ok(parity);
    };
    Ok(view
        .fixings
        .observe_for_pair(
            index,
            forward.base.code(),
            forward.quote.code(),
            *fixing_date,
            view.as_of,
        )?
        .unwrap_or(parity))
}

impl PricingRiskFactors for FxSwap {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        // Validated at construction to share keys with the far leg.
        self.near().risk_factors()
    }
}

impl FxSwap {
    /// The far outright that zeroes the swap given its near leg: the far
    /// leg's value is affine in its quote amount `−B·F` however it settles,
    /// so this is one division through the reading the pricer uses — the
    /// parity forward, or a cash settlement's printed fixing once it has
    /// printed.
    ///
    /// # Errors
    /// The pricer's own: a missing foreign discount curve or spot.
    pub fn fair_far_rate<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let near = self.near().npv(view)?;
        let far = self.far();
        let (spot, df_base, df_quote) = cip_forward(view, far)?;
        // npv_far(F) = fixed + per_quote·(−B·F), B the far base amount.
        let (fixed, per_quote) = match &far.settlement {
            Settlement::Physical => (df_base * spot * far.base_amount, df_quote),
            Settlement::Cash { settle, .. } => {
                let fixing = settlement_fixing(far, view, spot, df_base, df_quote)?;
                if *settle == far.quote {
                    (fixing * far.base_amount * df_quote, df_quote)
                } else {
                    (df_base * spot * far.base_amount, df_base * spot / fixing)
                }
            }
        };
        let marginal = per_quote * (-far.base_amount);
        require_annuity(&marginal, "fair_far_rate", "FxSwap")?;
        Ok(-(near + fixed) / marginal)
    }
}

impl<R: Scalar> Priceable<R> for FxSwap {
    /// The near leg plus the far leg, in the near leg's quote currency: a leg
    /// cash-settled in the other currency converts at spot.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        use crate::instruments::Product;
        let into = self.near().quote;
        let leg = |fwd: &FxForward| -> Result<R, PricingError> {
            let value = fwd.npv(view)?;
            Ok(match fwd.currency() {
                c if c == into => value,
                c => {
                    // The base leg's value, converted today: the base curve
                    // is the foreign one every leg of the swap resolves.
                    let foreign =
                        view.foreign
                            .as_ref()
                            .ok_or(PricingError::UnsupportedForProduct {
                                entry_point: "npv without a resolved foreign discount curve",
                                product: "FxSwap",
                            })?;
                    let pair = crate::marketdata::fx::CurrencyPair::new(c, into);
                    value * today_rate_between(view, pair, foreign, &view.disc, "FxSwap")?
                }
            })
        };
        Ok(leg(self.near())? + leg(self.far())?)
    }

    /// The fair far outright — what an FX-swap calibration instrument's quote is verified
    /// against.
    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.fair_far_rate(view)
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "FxSwap",
        })
    }
}

// --- FxOption ------------------------------------------------------------------

/// What every FX-option verb starts from: the parity forward to delivery,
/// the two discount factors, the option's life, and the surface.
struct FxOptionInputs<'v, 'a, R: Scalar> {
    spot: R,
    df_base: R,
    df_quote: R,
    forward: R,
    tau: f64,
    surface: &'v crate::marketdata::fx_vol::FxVolView<'a, R>,
}

fn fx_option_inputs<'v, 'a, R: Scalar>(
    view: &'v PricingView<'a, R>,
    option: &FxOption,
) -> Result<FxOptionInputs<'v, 'a, R>, PricingError> {
    let foreign = view
        .foreign
        .as_ref()
        .ok_or(PricingError::UnsupportedForProduct {
            entry_point: "npv without a resolved foreign discount curve",
            product: "FxOption",
        })?;
    let surface = view
        .fx_vol
        .as_ref()
        .ok_or(PricingError::UnsupportedForProduct {
            entry_point: "npv without a resolved vol surface",
            product: "FxOption",
        })?;
    let pair = crate::marketdata::fx::CurrencyPair::new(option.base, option.quote);
    let spot = today_rate_between(view, pair, foreign, &view.disc, "FxOption")?;
    let df_base = foreign.discount(option.delivery)?;
    let df_quote = view.disc.discount(option.delivery)?;
    let forward = spot * df_base / df_quote;
    // The surface's measure, not this function's. A vol is a quote per unit of
    // time, so counting the option's life here under a fixed ACT/365 would
    // price the surface's quotes under a convention the surface does not hold
    // — and the surface's own would reach only the interpolation between its
    // expiries, where it is nearly invisible.
    let tau = surface.year_fraction(option.expiry);
    Ok(FxOptionInputs {
        spot,
        df_base,
        df_quote,
        forward,
        tau,
        surface,
    })
}

impl FxOption {
    /// The option's value per unit of base notional in quote units,
    /// discounted to delivery: Black-76 on the forward when European,
    /// Barone-Adesi–Whaley on today's spot and the forward (the base rate
    /// its carry) when American.
    ///
    /// Limitation: an American exercise delivers on the stated delivery date,
    /// not the exercise date's spot date; upgrade if a book holds deep
    /// in-the-money Americans far from delivery.
    fn premium_per_unit<R: Scalar>(
        &self,
        inputs: &FxOptionInputs<'_, '_, R>,
        strike: f64,
        vol: R,
        tau: f64,
    ) -> Result<R, PricingError> {
        let not_lognormal = |_| PricingError::UnsupportedForProduct {
            entry_point: "a non-positive forward or strike",
            product: "FxOption",
        };
        if self.exercise == crate::statics::listed_future::ExerciseStyle::American {
            return Ok(crate::models::analytic::barone_adesi_whaley(
                inputs.spot,
                inputs.forward,
                strike,
                vol,
                tau,
                inputs.df_quote,
                self.kind,
            )
            .map_err(not_lognormal)?
            .value);
        }
        Ok(
            crate::models::analytic::black76(inputs.forward, strike, vol, tau, self.kind)
                .map_err(not_lognormal)?
                * inputs.df_quote,
        )
    }

    /// Settled on its delivery date, as an FX forward is: nothing is left
    /// to value, and the curves are not asked for a date behind them.
    /// An expired option whose delivery is ahead is not lapsed: it is the
    /// exercised exchange at the strike until delivery.
    fn lapsed(&self, as_of: jiff::civil::Date) -> bool {
        self.delivery <= as_of
    }

    /// [`resolved_strike`](Self::resolved_strike) on `view`, whose surface is
    /// read only by a delta-quoted strike.
    pub(crate) fn strike_on(&self, view: &PricingView<'_, f64>) -> Result<f64, PricingError> {
        match self.strike {
            Strike::Absolute(k) => Ok(k),
            Strike::AtDelta(_) => self.resolved_strike(&fx_option_inputs(view, self)?),
        }
    }

    /// The absolute strike the option prices at: as stated, or resolved from a
    /// delta label on the derivative-free projection — a delta-quoted trade is
    /// booked at the strike it resolves to, and that strike is then a contract
    /// term of the pricing call.
    fn resolved_strike<R: Scalar>(
        &self,
        inputs: &FxOptionInputs<'_, '_, R>,
    ) -> Result<f64, PricingError> {
        match self.strike {
            Strike::Absolute(k) => Ok(k),
            Strike::AtDelta(magnitude) => {
                // The label is the option's own delta under the surface's
                // convention; its kind signs it.
                let target = self.kind.sign() * magnitude;
                inputs
                    .surface
                    .strike_at_delta(
                        self.expiry,
                        target,
                        inputs.forward.value(),
                        inputs.df_base.value(),
                    )
                    .map_err(|_| PricingError::UnsupportedForProduct {
                        entry_point: "strike from an unreachable delta label",
                        product: "FxOption",
                    })
            }
        }
    }

    /// What the option resolved to: forward, strike, vol, delta, and time.
    ///
    /// # Errors
    /// As [`Priceable::npv`].
    pub fn diagnostics<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<FxOptionDiagnostics, PricingError> {
        let inputs = fx_option_inputs(view, self)?;
        let strike = self.resolved_strike(&inputs)?;
        let vol = inputs
            .surface
            .vol_at_strike(self.expiry, strike, inputs.forward, inputs.df_base)
            .map_err(|e| PricingError::MarketData(e.into()))?
            .value();
        let delta = crate::marketdata::fx_vol::delta(
            inputs.forward.value(),
            strike,
            vol,
            inputs.tau,
            inputs.df_base.value(),
            inputs.surface.convention(),
            self.kind,
        );
        Ok(FxOptionDiagnostics {
            forward: inputs.forward.value(),
            strike,
            vol,
            delta,
            expiry_years: inputs.tau,
        })
    }

    /// The option's passive value at a stated flat volatility — the surface
    /// pricer with one input replaced, so a strategy solve prices exactly what
    /// the market prices. The strike still resolves on the surface: a
    /// delta-labelled strike is a contract term, not a function of the vol
    /// being solved for.
    ///
    /// # Errors
    /// As [`Priceable::npv`].
    pub fn npv_at_vol(&self, view: &PricingView<'_, f64>, vol: f64) -> Result<f64, PricingError> {
        self.value_with_vol(view, Some(vol))
    }

    fn value_with_vol<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        override_vol: Option<R>,
    ) -> Result<R, PricingError> {
        let unsupported = |entry_point| PricingError::UnsupportedForProduct {
            entry_point,
            product: "FxOption",
        };
        if self.lapsed(view.as_of) {
            return Ok(R::additive_identity());
        }
        self.check_terms()
            .map_err(|refused| unsupported(refused.reason()))?;
        if let Some(exercised) = self.exercise_decision {
            if view.as_of < self.expiry {
                return Err(unsupported("exercise decision before expiry"));
            }
            if !exercised {
                return Ok(R::additive_identity());
            }
            let Strike::Absolute(k) = self.strike else {
                return Err(unsupported("exercise without fixed strike"));
            };
            let foreign = view
                .foreign
                .as_ref()
                .ok_or_else(|| unsupported("exercise without base curve"))?;
            let pair = crate::CurrencyPair::new(self.base, self.quote);
            let spot = today_rate_between(view, pair, foreign, &view.disc, "FxOption")?;
            return Ok((spot * foreign.discount(self.delivery)?
                - view.disc.discount(self.delivery)? * k)
                * (self.kind.sign() * self.notional_base));
        }
        if self.barrier.is_some() && view.as_of > self.expiry {
            return Err(unsupported(
                "expired FX barrier requires a recorded exercise decision",
            ));
        }
        let inputs = fx_option_inputs(view, self)?;
        let strike = self.resolved_strike(&inputs)?;
        // A cash-settled option whose fixing has been read pays its pinned
        // payoff on delivery: in quote units discounted on the quote curve,
        // or in base units — the payoff over the fixing — on the base curve.
        // Before the fixing it is the physical option, at spot in base units.
        if let crate::instruments::fx::Settlement::Cash {
            index,
            fixing_date,
            settle,
        } = &self.settlement
            && let Some(fixed) = view.fixings.observe_for_pair(
                index,
                self.base.code(),
                self.quote.code(),
                *fixing_date,
                view.as_of,
            )?
        {
            let intrinsic = match self.kind {
                crate::models::analytic::OptionKind::Call => fixed - strike,
                crate::models::analytic::OptionKind::Put => R::from(strike) - fixed,
            };
            let payoff = if intrinsic.value() > 0.0 {
                intrinsic
            } else {
                R::additive_identity()
            };
            let value = if *settle == self.quote {
                payoff * inputs.df_quote
            } else {
                payoff / fixed * inputs.df_base
            };
            return Ok(value * self.notional_base);
        }
        // Without a recorded decision the option is worth its intrinsic on
        // the current delivery forward, with no vol.
        let (vol, tau) = if self.expiry <= view.as_of {
            (R::additive_identity(), 0.0)
        } else if let Some(vol) = override_vol {
            (vol, inputs.tau)
        } else if self.vanna_volga {
            (
                inputs
                    .surface
                    .vol_at_quote(self.expiry, crate::DeltaQuote::Atm)
                    .map_err(|e| PricingError::MarketData(e.into()))?,
                inputs.tau,
            )
        } else {
            let vol = inputs
                .surface
                .vol_at_strike(self.expiry, strike, inputs.forward, inputs.df_base)
                .map_err(|e| PricingError::MarketData(e.into()))?;
            (vol, inputs.tau)
        };
        if self.barrier.is_some() || self.vanna_volga {
            return self.exotic_value(view, &inputs, strike, vol, tau, override_vol.is_none());
        }
        let value = self.premium_per_unit(&inputs, strike, vol, tau)? * self.notional_base;
        Ok(if self.currency_of_value() == self.quote {
            value
        } else {
            value / inputs.spot
        })
    }

    fn exotic_value<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        inputs: &FxOptionInputs<'_, '_, R>,
        strike: f64,
        vol: R,
        tau: f64,
        use_smile: bool,
    ) -> Result<R, PricingError> {
        let unsupported = |entry_point| PricingError::UnsupportedForProduct {
            entry_point,
            product: "FxOption",
        };
        let expiry_forward = if self.expiry == view.as_of {
            inputs.spot
        } else {
            let base = view
                .foreign
                .as_ref()
                .ok_or_else(|| unsupported("missing base curve"))?;
            inputs.spot * base.discount(self.expiry)? / view.disc.discount(self.expiry)?
        };
        let anchors = if self.vanna_volga && use_smile && tau > 0. {
            let mut nodes = [(R::additive_identity(), R::additive_identity()); 3];
            for (node, quote) in nodes.iter_mut().zip([
                crate::DeltaQuote::Put(0.25),
                crate::DeltaQuote::Atm,
                crate::DeltaQuote::Call(0.25),
            ]) {
                let sigma = inputs
                    .surface
                    .vol_at_quote(self.expiry, quote)
                    .map_err(|e| PricingError::MarketData(e.into()))?;
                let k = crate::marketdata::fx_vol::node_strike_in(
                    quote,
                    sigma,
                    inputs.forward,
                    tau,
                    inputs.df_base,
                    inputs.surface.convention(),
                )
                .map_err(|e| PricingError::MarketData(e.into()))?;
                *node = (k, sigma);
            }
            Some(nodes)
        } else {
            None
        };
        crate::models::fx_barrier::price(
            inputs.spot,
            expiry_forward,
            inputs.forward,
            strike,
            vol,
            tau,
            self.kind,
            self.barrier.as_deref().copied(),
            anchors,
        )
        .map(|x| x * inputs.df_quote * self.notional_base)
        .map_err(unsupported)
    }
}

impl PricingRiskFactors for FxOption {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let factors = RiskFactors::discounted_by(&self.quote_collateral)
            .also_discounted_by(&self.base_collateral);
        Ok(if self.exercise_decision.is_some() {
            factors
        } else {
            factors.with_vol_surface(crate::CurrencyPair::new(self.base, self.quote))
        })
    }
}

impl<R: Scalar> Priceable<R> for FxOption {
    /// `notional · black76(F, K, σ(K), τ) · DF_quote(delivery)` in the quote
    /// currency, with `F` the parity forward to delivery and `σ(K)` read off
    /// the surface **in the mode** — so vega per node flows; Barone-Adesi–Whaley
    /// in its place when American. A cash-settled
    /// option paying in its base currency values there, at spot, as an NDF
    /// does.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.value_with_vol(view, None)
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "FxOption",
        })
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "FxOption",
        })
    }
}

use crate::instruments::fx::{FxExotic, FxPayoff};
impl PricingRiskFactors for FxExotic {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let factors = self.option.risk_factors()?;
        Ok(if matches!(self.payoff, FxPayoff::Quanto { .. }) {
            factors.also_discounted_by_each(std::slice::from_ref(&self.payout))
        } else {
            factors
        })
    }
}
impl<R: Scalar> Priceable<R> for FxExotic {
    fn par_rate(&self, _: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "FxExotic",
        })
    }
    fn npv(&self, v: &PricingView<'_, R>) -> Result<R, PricingError> {
        let o = &self.option;
        if v.as_of >= o.expiry {
            return Ok(R::additive_identity());
        }
        let x = fx_option_inputs(v, o)?;
        let k = o.resolved_strike(&x)?;
        let vol = x
            .surface
            .vol_at_strike(o.expiry, k, x.forward, x.df_base)
            .map_err(|e| PricingError::MarketData(e.into()))?;
        let t = x.tau;
        let bad = || PricingError::MalformedDeclaration {
            product: "FxExotic",
            detail:
                "require positive spot, forward, expiry time and nonnegative lognormal volatility"
                    .into(),
        };
        if !(x.spot.value() > 0. && x.forward.value() > 0. && vol.value() >= 0. && t > 0.) {
            return Err(bad());
        }
        let black = |f, s| crate::black76(f, k, s, t, o.kind).map_err(|_| bad());
        let value = match self.payoff {
            FxPayoff::Digital => {
                let side = match o.kind {
                    crate::OptionKind::Call => 1.,
                    crate::OptionKind::Put => -1.,
                };
                let sd = vol * t.sqrt();
                let prob = if sd.value() == 0. {
                    R::from(if (x.forward.value() - k) * side > 0. {
                        1.
                    } else {
                        0.
                    })
                } else {
                    crate::norm_cdf((((x.forward / k).ln() / sd) - sd * 0.5) * side)
                };
                x.df_quote * prob
            }
            FxPayoff::GeometricAsian => {
                let mean = (x.spot * x.forward).sqrt() * (-(vol * vol) * (t / 12.)).exponential();
                x.df_quote * black(mean, vol / 3f64.sqrt())?
            }
            FxPayoff::Quanto {
                conversion,
                cross_vol,
                correlation,
                ..
            } => {
                let df = v
                    .foreign_basket
                    .first()
                    .ok_or_else(bad)?
                    .discount(o.expiry)?;
                let adjusted = x.forward * (vol * (-correlation * cross_vol * t)).exponential();
                df * black(adjusted, vol)? * conversion
            }
        };
        Ok(value * o.notional_base)
    }
}
