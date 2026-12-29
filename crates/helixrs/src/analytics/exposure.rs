//! Exposure and bilateral value adjustments for a single netting set.
//! Future values are undiscounted and already net of signed collateral.
use crate::market::frame::{Column, Records};
mod basket;
pub use basket::{CollateralAsset, CollateralBasket};

/// Two-way variation margin for one netting set. All amounts are in
/// reporting currency. Positive collateral is held, negative is posted.
#[derive(Clone, Copy, Debug)]
pub struct MarginAgreement {
    /// Unsecured positive value allowed to the counterparty.
    pub counterparty_threshold: f64,
    /// Unsecured negative value allowed to us, as a positive magnitude.
    pub own_threshold: f64,
    /// Smallest absolute change that triggers a transfer.
    pub minimum_transfer: f64,
    /// Signed fixed collateral added to the variation margin target.
    pub independent_amount: f64,
    /// Signed settled balance before the first observation.
    pub initial_balance: f64,
    /// Spacing between calls in grid steps, starting at observation zero.
    pub call_every: usize,
    /// Grid steps between a call and its settlement.
    pub settlement_lag: usize,
    /// Steps to look back for the balance available at closeout.
    pub margin_period: usize,
}

impl Default for MarginAgreement {
    fn default() -> Self {
        Self {
            counterparty_threshold: 0.,
            own_threshold: 0.,
            minimum_transfer: 0.,
            independent_amount: 0.,
            initial_balance: 0.,
            call_every: 1,
            settlement_lag: 0,
            margin_period: 0,
        }
    }
}

impl MarginAgreement {
    /// Check cash terms and call frequency.
    /// # Errors
    /// Returns an error for non-finite amounts, negative thresholds or minimum,
    /// or a zero call frequency.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.call_every == 0 {
            return Err("call_every must be positive");
        }
        if !self.independent_amount.is_finite()
            || !self.initial_balance.is_finite()
            || [
                self.counterparty_threshold,
                self.own_threshold,
                self.minimum_transfer,
            ]
            .iter()
            .any(|x| !x.is_finite() || *x < 0.)
        {
            return Err(
                "cash terms must be finite with nonnegative thresholds and minimum transfer",
            );
        }
        Ok(())
    }

    fn process(
        &self,
        values: &[f64],
        mut emit: impl FnMut(f64, f64, f64, f64),
    ) -> Result<(), &'static str> {
        self.validate()?;
        if values.is_empty() {
            return Err("empty margin path");
        }
        let mut committed = self.initial_balance;
        let mut targets = Vec::with_capacity(values.len());
        for (i, &value) in values.iter().enumerate() {
            let mut transfer = 0.;
            if i.is_multiple_of(self.call_every) {
                let target = self.target(value);
                // Include pending transfers when measuring the next call.
                let change = target - committed;
                if change.abs() >= self.minimum_transfer {
                    transfer = change;
                    committed = target;
                }
            }
            targets.push(committed);
            let settled = i.checked_sub(self.settlement_lag);
            let balance = settled.map_or(self.initial_balance, |k| targets[k]);
            let frozen = settled
                .and_then(|k| k.checked_sub(self.margin_period))
                .map_or(self.initial_balance, |k| targets[k]);
            let net = value - frozen;
            if !net.is_finite() || !transfer.is_finite() {
                return Err("non-finite margin or exposure");
            }
            emit(transfer, balance, frozen, net);
        }
        Ok(())
    }

    /// Call, settled balance, frozen closeout collateral and residual value by step.
    /// # Errors
    /// Rejects invalid terms, empty paths and non-finite values.
    pub fn schedule(&self, values: &[f64]) -> Result<Records, &'static str> {
        let mut cols: [Vec<f64>; 4] = std::array::from_fn(|_| Vec::with_capacity(values.len()));
        self.process(values, |a, b, c, d| {
            for (column, value) in cols.iter_mut().zip([a, b, c, d]) {
                column.push(value);
            }
        })?;
        Ok(Records::new(
            ["call", "balance", "closeout_collateral", "net"]
                .into_iter()
                .zip(cols.map(Column::Number))
                .collect(),
        ))
    }

    /// Apply cash margin to each path before aggregation and quantile selection.
    /// # Errors
    /// Propagates invalid margin terms, paths, time grids or weights.
    pub fn profile(
        &self,
        times: &[f64],
        paths: &[Vec<f64>],
        weights: Option<&[f64]>,
        quantile: f64,
    ) -> Result<ExposureProfile, &'static str> {
        let mut residuals = Vec::with_capacity(paths.len());
        for path in paths {
            let mut net = Vec::with_capacity(path.len());
            self.process(path, |_, _, _, x| net.push(x))?;
            residuals.push(net);
        }
        ExposureProfile::new(times, &residuals, weights, quantile)
    }
}

/// One collateral asset. Prices and haircuts include time zero and every
/// observation. Annual simple remuneration rates apply to each interval.
#[derive(Debug, Clone)]
pub struct CollateralPath {
    prices: Vec<f64>,
    haircuts: Vec<f64>,
    rates: Vec<f64>,
}

impl CollateralPath {
    /// Prices are reporting-currency amounts per unit. Use unit prices for
    /// cash. Omitted haircuts and rates are zero.
    /// # Errors
    /// Rejects nonpositive prices, invalid haircuts, misaligned grids or
    /// non-finite inputs.
    pub fn new(
        prices: Vec<f64>,
        haircuts: Option<Vec<f64>>,
        rates: Option<Vec<f64>>,
    ) -> Result<Self, &'static str> {
        let n = prices.len();
        if n < 2 || prices.iter().any(|p| !p.is_finite() || *p <= 0.) {
            return Err("supply positive finite prices at time zero and every observation");
        }
        let haircuts = haircuts.unwrap_or_else(|| vec![0.; n]);
        let rates = rates.unwrap_or_else(|| vec![0.; n - 1]);
        if haircuts.len() != n || haircuts.iter().any(|h| !(0.0..1.0).contains(h)) {
            return Err("supply one haircut in [0, 1) per price");
        }
        if rates.len() != n - 1 || rates.iter().any(|r| !r.is_finite()) {
            return Err("supply one finite annual remuneration rate per interval");
        }
        Ok(Self {
            prices,
            haircuts,
            rates,
        })
    }

    fn eligible(&self, i: usize) -> f64 {
        self.prices[i] * (1. - self.haircuts[i])
    }
}

// Settled balances are stored in remuneration account units. A frozen
// balance excludes later settlements and retains its accrued remuneration.
struct Position {
    initial: f64,
    units: f64,
    pending: f64,
    growth: f64,
    calls: Vec<f64>,
    settled: Vec<f64>,
    earned: f64,
}

impl Position {
    fn new(initial: f64) -> Self {
        Self {
            initial,
            units: initial,
            pending: 0.,
            growth: 1.,
            calls: vec![],
            settled: vec![],
            earned: 0.,
        }
    }

    fn advance(&mut self, i: usize, lag: usize, accrual: f64) -> Result<(), &'static str> {
        self.growth *= 1. + accrual;
        if !self.growth.is_finite() || self.growth <= 0. {
            return Err("invalid remuneration factor");
        }
        self.earned = self.units * accrual;
        self.units += self.earned;
        if lag > 0
            && let Some(j) = i.checked_sub(lag)
        {
            self.units += self.calls[j];
            self.pending -= self.calls[j];
        }
        Ok(())
    }

    fn transfer(&mut self, terms: &MarginAgreement, call: f64) -> f64 {
        let i = self.calls.len();
        self.calls.push(call);
        if terms.settlement_lag == 0 {
            self.units += call;
        } else {
            self.pending += call;
        }
        self.settled.push(self.units / self.growth);
        if terms.margin_period == 0 {
            self.units
        } else {
            i.checked_sub(terms.margin_period)
                .map_or(self.initial, |k| self.settled[k])
                * self.growth
        }
    }
}

impl MarginAgreement {
    pub(crate) fn target(&self, value: f64) -> f64 {
        self.independent_amount + (value - self.counterparty_threshold).max(0.)
            - (-value - self.own_threshold).max(0.)
    }

    fn secured(
        &self,
        times: &[f64],
        values: &[f64],
        asset: &CollateralPath,
        mut emit: impl FnMut([f64; 9]),
    ) -> Result<(), &'static str> {
        self.validate()?;
        if values.len() != times.len() || values.len() != asset.rates.len() {
            return Err("expected matching times, net values and collateral intervals");
        }
        let mut p = Position::new(self.initial_balance / asset.eligible(0));
        let mut prev = 0.;
        for (i, (&time, &value)) in times.iter().zip(values).enumerate() {
            if !time.is_finite() || time <= prev || !value.is_finite() {
                return Err("expected increasing positive times and finite values");
            }
            p.advance(i, self.settlement_lag, asset.rates[i] * (time - prev))?;
            prev = time;
            let price = asset.prices[i + 1];
            let eligible = asset.eligible(i + 1);
            let mut call = 0.;
            if i.is_multiple_of(self.call_every) {
                let difference = self.target(value) - (p.units + p.pending) * eligible;
                if difference.abs() >= self.minimum_transfer {
                    call = difference / eligible;
                }
            }
            let closeout = p.transfer(self, call) * eligible;
            let row = [
                call * eligible,
                call,
                p.units,
                p.units * price,
                p.units * eligible,
                p.earned * price,
                p.pending,
                closeout,
                value - closeout,
            ];
            if !row.iter().all(|x| x.is_finite()) || !p.settled[i].is_finite() {
                return Err("non-finite collateral or exposure");
            }
            emit(row);
        }
        Ok(())
    }

    /// Signed call value and units, settled units, gross and haircut-adjusted
    /// balances, remuneration, pending units, closeout collateral and net PV.
    /// # Errors
    /// Rejects invalid terms, misaligned inputs or invalid accrued amounts.
    pub fn collateral_schedule(
        &self,
        times: &[f64],
        values: &[f64],
        asset: &CollateralPath,
    ) -> Result<Records, &'static str> {
        let mut cols: [Vec<f64>; 9] = std::array::from_fn(|_| Vec::with_capacity(times.len()));
        self.secured(times, values, asset, |row| {
            for (col, x) in cols.iter_mut().zip(row) {
                col.push(x);
            }
        })?;
        Ok(Records::new(
            [
                "call",
                "call_units",
                "units",
                "market_value",
                "balance",
                "remuneration",
                "pending_units",
                "closeout_collateral",
                "net",
            ]
            .into_iter()
            .zip(cols.map(Column::Number))
            .collect(),
        ))
    }

    /// Apply one collateral path per value path before aggregating exposures.
    /// # Errors
    /// Rejects invalid schedules, path counts, weights or quantiles.
    pub fn collateral_profile(
        &self,
        times: &[f64],
        paths: &[Vec<f64>],
        assets: &[CollateralPath],
        weights: Option<&[f64]>,
        quantile: f64,
    ) -> Result<ExposureProfile, &'static str> {
        if paths.len() != assets.len() {
            return Err("expected one collateral path per value path");
        }
        let mut net = Vec::with_capacity(paths.len());
        for (path, asset) in paths.iter().zip(assets) {
            let mut residuals = Vec::with_capacity(times.len());
            self.secured(times, path, asset, |row| residuals.push(row[8]))?;
            net.push(residuals);
        }
        ExposureProfile::new(times, &net, weights, quantile)
    }
}

/// Path-dependent adjustments and an independent control with the same
/// weighted counterparty survival probabilities at all observation times.
#[derive(Debug, Clone)]
pub struct WrongWayRisk {
    /// Adjustments conditional on each path, averaged using its probability.
    pub conditional: ValuationAdjustments,
    /// Adjustments under independence at the implied marginal survival curve.
    pub independent: ValuationAdjustments,
    /// Implied counterparty survival at the profile times.
    pub marginal_survival: Vec<f64>,
}

impl WrongWayRisk {
    /// Additional loss relative to independence. Negative indicates right-way risk.
    pub fn cva_change(&self) -> f64 {
        self.conditional.cva - self.independent.cva
    }
}

/// Weighted positive and negative exposure magnitudes and upper positive
/// quantiles at increasing future year fractions.
#[derive(Debug, Clone)]
pub struct ExposureProfile {
    times: Vec<f64>,
    positive: Vec<f64>,
    negative: Vec<f64>,
    quantiles: Vec<f64>,
    paths: Vec<Vec<f64>>,
    weights: Vec<f64>,
}

/// Discounted costs and benefit in the reporting currency.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct ValuationAdjustments {
    /// Expected counterparty default loss.
    pub cva: f64,
    /// Expected benefit on own default.
    pub dva: f64,
    /// Cost of funding positive exposure until first default.
    pub fva: f64,
}

impl ValuationAdjustments {
    /// Add this signed amount to the clean value.
    pub fn net(self) -> f64 {
        self.dva - self.cva - self.fva
    }
}

/// Average joint survival over an interval, given both parties alive at its
/// start and constant intensities that accumulate to `hazard` across it. One
/// party's own cumulative hazard times this is its chance to default first.
pub(crate) fn mean_joint_survival(hazard: f64) -> f64 {
    if hazard == 0. {
        1.
    } else {
        -(-hazard).exp_m1() / hazard
    }
}

impl ExposureProfile {
    /// Each path has one signed value per future time. Weights are relative
    /// probabilities. PFE is the first positive-part value whose cumulative
    /// weight reaches the specified probability, without interpolation.
    ///
    /// # Errors
    /// Rejects invalid grids, paths, quantiles, weights and non-finite values.
    pub fn new(
        times: &[f64],
        paths: &[Vec<f64>],
        weights: Option<&[f64]>,
        quantile: f64,
    ) -> Result<Self, &'static str> {
        if times.is_empty()
            || times.iter().any(|t| !t.is_finite() || *t <= 0.)
            || times.windows(2).any(|w| w[0] >= w[1])
        {
            return Err("times must be positive, finite and strictly increasing");
        }
        if !(quantile > 0. && quantile <= 1.) {
            return Err("quantile must be in (0, 1]");
        }
        if paths.is_empty()
            || paths
                .iter()
                .any(|p| p.len() != times.len() || !p.iter().all(|x| x.is_finite()))
        {
            return Err("supply at least one path of finite values, one value per time");
        }
        if weights
            .is_some_and(|w| w.len() != paths.len() || w.iter().any(|x| !x.is_finite() || *x < 0.))
        {
            return Err("expected one finite nonnegative weight per path");
        }
        let weighted: Vec<_> = paths
            .iter()
            .enumerate()
            .map(|(i, p)| (p, weights.map_or(1., |w| w[i])))
            .filter(|(_, w)| *w > 0.)
            .collect();
        let total: f64 = weighted.iter().map(|(_, w)| w).sum();
        if total == 0. || !total.is_finite() {
            return Err("total weight must be finite and positive");
        }
        let mut positive = vec![0.; times.len()];
        let mut negative = positive.clone();
        let mut quantiles = positive.clone();
        let mut samples = Vec::with_capacity(weighted.len());
        for i in 0..times.len() {
            samples.clear();
            for &(path, w) in &weighted {
                let pv = path[i];
                positive[i] += pv.max(0.) * (w / total);
                negative[i] += (-pv).max(0.) * (w / total);
                samples.push((pv.max(0.), w));
            }
            if !(positive[i].is_finite() && negative[i].is_finite()) {
                return Err("exposure overflow");
            }
            samples.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            let mut cumulative = 0.;
            for &(value, w) in &samples {
                cumulative += w;
                quantiles[i] = value;
                if quantile < 1. && cumulative >= quantile * total {
                    break;
                }
            }
        }
        Ok(Self {
            times: times.to_vec(),
            positive,
            negative,
            quantiles,
            paths: paths.to_vec(),
            weights: (0..paths.len())
                .map(|i| weights.map_or(1., |w| w[i]) / total)
                .collect(),
        })
    }

    /// Future year fractions, expected positive and negative magnitudes and PFE.
    pub fn records(&self) -> Records {
        Records::new(vec![
            ("years", Column::Number(self.times.clone())),
            ("ee", Column::Number(self.positive.clone())),
            ("ene", Column::Number(self.negative.clone())),
            ("pfe", Column::Number(self.quantiles.clone())),
        ])
    }

    /// Independent piecewise constant default intensities. Hold each
    /// end-of-interval exposure, discount factor and annual decimal funding
    /// spread constant over its interval. Integrate joint survival exactly.
    ///
    /// # Errors
    /// Rejects unaligned or invalid curves, recoveries or non-finite results.
    pub fn adjustments(
        &self,
        discounts: &[f64],
        counterparty: &[f64],
        own: &[f64],
        funding: &[f64],
        counterparty_recovery: f64,
        own_recovery: f64,
    ) -> Result<ValuationAdjustments, &'static str> {
        self.integrate(
            discounts,
            counterparty,
            own,
            funding,
            [counterparty_recovery, own_recovery],
            |i| (self.positive[i], self.negative[i]),
        )
    }

    /// Pair each signed exposure path with its conditional counterparty
    /// survival curve. Own default, discounting and funding inputs are shared.
    /// The independent control uses the weighted marginal counterparty curve.
    /// # Errors
    /// Rejects missing, misaligned or invalid curves and recoveries.
    pub fn wrong_way_adjustments(
        &self,
        discounts: &[f64],
        conditional_survival: &[Vec<f64>],
        own: &[f64],
        funding: &[f64],
        counterparty_recovery: f64,
        own_recovery: f64,
    ) -> Result<WrongWayRisk, &'static str> {
        if conditional_survival.len() != self.paths.len() {
            return Err("expected one counterparty survival curve per exposure path");
        }
        let mut conditional = ValuationAdjustments::default();
        let mut marginal = vec![0.; self.times.len()];
        let mut sums = vec![0.; self.times.len()];
        let mut mass = 0.;
        for ((path, curve), &weight) in self
            .paths
            .iter()
            .zip(conditional_survival)
            .zip(&self.weights)
        {
            let exposure = |i: usize| (path[i].max(0.), (-path[i]).max(0.));
            let r = self.integrate(
                discounts,
                curve,
                own,
                funding,
                [counterparty_recovery, own_recovery],
                exposure,
            )?;
            if weight == 0. {
                continue;
            }
            mass += weight;
            for (sum, s) in sums.iter_mut().zip(curve) {
                *sum += weight * s;
            }
            conditional.cva += weight * r.cva;
            conditional.dva += weight * r.dva;
            conditional.fva += weight * r.fva;
        }
        for (out, sum) in marginal.iter_mut().zip(sums) {
            *out = sum / mass;
        }
        conditional.cva /= mass;
        conditional.dva /= mass;
        conditional.fva /= mass;
        if !conditional.net().is_finite() {
            return Err("conditional adjustment overflow");
        }
        let independent = self.adjustments(
            discounts,
            &marginal,
            own,
            funding,
            counterparty_recovery,
            own_recovery,
        )?;
        Ok(WrongWayRisk {
            conditional,
            independent,
            marginal_survival: marginal,
        })
    }

    fn integrate(
        &self,
        discounts: &[f64],
        counterparty: &[f64],
        own: &[f64],
        funding: &[f64],
        recoveries: [f64; 2],
        exposure: impl Fn(usize) -> (f64, f64),
    ) -> Result<ValuationAdjustments, &'static str> {
        let [counterparty_recovery, own_recovery] = recoveries;
        if [discounts, counterparty, own, funding]
            .iter()
            .any(|v| v.len() != self.times.len())
        {
            return Err("each curve must have one value per exposure time");
        }
        if ![counterparty_recovery, own_recovery]
            .iter()
            .all(|r| (0.0..=1.0).contains(r))
        {
            return Err("recoveries must be in [0, 1]");
        }
        let mut result = ValuationAdjustments::default();
        let (mut prev, mut c, mut o) = (0., 1_f64, 1_f64);
        for (i, &time) in self.times.iter().enumerate() {
            let (d, s, t, f) = (discounts[i], counterparty[i], own[i], funding[i]);
            if !(d > 0. && d.is_finite() && f.is_finite() && f >= 0.) {
                return Err(
                    "expected positive discount factors and nonnegative finite funding spreads",
                );
            }
            if !(s > 0. && s <= c && t > 0. && t <= o) {
                return Err(
                    "survival probabilities must be positive, at most one and nonincreasing",
                );
            }
            let a = c.ln() - s.ln();
            let b = o.ln() - t.ln();
            let h = a + b;
            let alive = d * c * o * mean_joint_survival(h);
            let (positive, negative) = exposure(i);
            result.cva += alive * a * (1. - counterparty_recovery) * positive;
            result.dva += alive * b * (1. - own_recovery) * negative;
            result.fva += alive * f * (time - prev) * positive;
            (prev, c, o) = (time, s, t);
        }
        if !result.net().is_finite() {
            return Err("adjustment overflow");
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn competing_defaults_and_funding_match_constant_exposure() {
        let profile = ExposureProfile::new(
            &[0.5, 2.],
            &[vec![80.; 2], vec![-40.; 2]],
            Some(&[1., 3.]),
            0.95,
        )
        .unwrap();
        assert_eq!(profile.positive, [20.; 2]);
        assert_eq!(profile.negative, [30.; 2]);
        assert_eq!(profile.quantiles, [80.; 2]);
        let s = [(-0.01_f64).exp(), (-0.04_f64).exp()];
        let r = profile
            .adjustments(&[1.; 2], &s, &s, &[0.01; 2], 0.4, 0.5)
            .unwrap();
        let default = 1. - (-0.08_f64).exp();
        assert!((r.cva - 6. * default).abs() < 1e-12);
        assert!((r.dva - 7.5 * default).abs() < 1e-12);
        assert!((r.fva - 5. * default).abs() < 1e-12);
        let one = [1.; 2];
        let no_default = profile
            .adjustments(&one, &one, &one, &[0.01; 2], 0., 0.)
            .unwrap();
        assert_eq!(no_default.net(), -0.4);
    }

    #[test]
    fn invalid_exposure_inputs_are_rejected() {
        let p = [vec![1., 2.]];
        let times = [1., 2.];
        assert!(ExposureProfile::new(&times, &p, Some(&[0.]), 1.).is_err());
        assert!(ExposureProfile::new(&[1., 1.], &p, None, 1.).is_err());
        assert!(ExposureProfile::new(&times, &p, None, f64::NAN).is_err());
        let profile = ExposureProfile::new(&times, &p, None, 1.).unwrap();
        let one = [1.; 2];
        for bad in [[0.9, 1.], [0.9, 0.], [1., f64::NAN]] {
            assert!(profile.adjustments(&one, &bad, &one, &one, 0., 0.).is_err());
        }
    }

    #[test]
    fn pending_calls_and_frozen_balances_have_separate_dates() {
        let agreement = MarginAgreement {
            counterparty_threshold: 10.,
            own_threshold: 5.,
            minimum_transfer: 5.,
            initial_balance: 2.,
            settlement_lag: 2,
            margin_period: 1,
            ..Default::default()
        };
        let schedule = agreement.schedule(&[30., 32., 35., -15., 0., 4.]).unwrap();
        assert_eq!(
            schedule["call"].numbers().unwrap(),
            &[18., 0., 5., -35., 10., 0.]
        );
        assert_eq!(
            schedule["balance"].numbers().unwrap(),
            &[2., 2., 20., 20., 25., -10.]
        );
        assert_eq!(
            schedule["closeout_collateral"].numbers().unwrap(),
            &[2., 2., 2., 20., 20., 25.]
        );
        assert_eq!(
            schedule["net"].numbers().unwrap(),
            &[28., 30., 33., -35., -20., -21.]
        );
    }

    #[test]
    fn same_marginal_different_default_exposure_pairing() {
        let p = ExposureProfile::new(&[1.], &[vec![100.], vec![0.]], None, 0.95).unwrap();
        for (s, delta) in [([0.8, 1.], 3.), ([0.9, 0.9], 0.), ([1., 0.8], -3.)] {
            let r = p
                .wrong_way_adjustments(&[1.], &[vec![s[0]], vec![s[1]]], &[1.], &[0.], 0.4, 0.4)
                .unwrap();
            assert!((r.independent.cva - 3.).abs() < 1e-12);
            assert!((r.cva_change() - delta).abs() < 1e-12);
        }
    }

    #[test]
    fn margin_is_applied_before_exposure_and_default_weighting() {
        let paths = [vec![10., 40.], vec![-10., -30.]];
        let agreement = MarginAgreement {
            margin_period: 1,
            ..Default::default()
        };
        let p = agreement
            .profile(&[1., 2.], &paths, Some(&[1., 3.]), 0.95)
            .unwrap();
        assert_eq!(p.positive, [2.5, 7.5]);
        assert_eq!(p.negative, [7.5, 15.]);
        let r = p
            .wrong_way_adjustments(
                &[1.; 2],
                &[vec![1., 0.8], vec![1., 1.]],
                &[1.; 2],
                &[0.; 2],
                0.4,
                0.4,
            )
            .unwrap();
        assert!((r.conditional.cva - 0.9).abs() < 1e-12);
        assert!((r.independent.cva - 0.225).abs() < 1e-12);
        assert!(
            p.wrong_way_adjustments(&[1.; 2], &[vec![1., 0.8]], &[1.; 2], &[0.; 2], 0.4, 0.4)
                .is_err()
        );
    }
    #[test]
    fn frozen_security_reprices_through_the_margin_period() {
        let csa = MarginAgreement {
            margin_period: 1,
            ..Default::default()
        };
        let asset =
            CollateralPath::new(vec![100., 100., 80.], Some(vec![0., 0.1, 0.25]), None).unwrap();
        let ledger = csa
            .collateral_schedule(&[0.5, 1.], &[90., 90.], &asset)
            .unwrap();
        assert_eq!(ledger["call_units"].numbers().unwrap(), &[1., 0.5]);
        assert_eq!(ledger["market_value"].numbers().unwrap(), &[100., 120.]);
        assert_eq!(ledger["net"].numbers().unwrap(), &[90., 30.]);
    }

    #[test]
    fn interest_starts_at_settlement_and_survives_freeze() {
        let csa = MarginAgreement {
            settlement_lag: 1,
            margin_period: 1,
            call_every: 3,
            ..Default::default()
        };
        let asset = CollateralPath::new(vec![1.; 4], None, Some(vec![0.1, 0.1, 0.04])).unwrap();
        let ledger = csa
            .collateral_schedule(&[0.5, 1., 1.25], &[-100.; 3], &asset)
            .unwrap();
        assert_eq!(ledger["pending_units"].numbers().unwrap(), &[-100., 0., 0.]);
        assert_eq!(ledger["remuneration"].numbers().unwrap(), &[0., 0., -1.]);
        assert_eq!(ledger["balance"].numbers().unwrap(), &[0., -100., -101.]);
        assert!((ledger["net"].numbers().unwrap()[2] - 1.).abs() < 1e-10);
    }

    #[test]
    fn margin_path_validation_and_cash_equivalence() {
        assert!(CollateralPath::new(vec![1., 1.], Some(vec![0., 1.]), None).is_err());
        assert!(CollateralPath::new(vec![1., 0.], None, None).is_err());
        let csa = MarginAgreement {
            initial_balance: 5.,
            settlement_lag: 1,
            minimum_transfer: 3.,
            margin_period: 1,
            ..Default::default()
        };
        let values = [20., 21., -10., 35.];
        let cash = CollateralPath::new(vec![1.; 5], None, None).unwrap();
        let actual = csa
            .collateral_schedule(&[1., 2., 3., 4.], &values, &cash)
            .unwrap();
        let expected = csa.schedule(&values).unwrap();
        for key in ["call", "balance", "closeout_collateral", "net"] {
            assert_eq!(expected[key].numbers(), actual[key].numbers());
        }
        let bad = CollateralPath::new(vec![1.; 2], None, Some(vec![-1.])).unwrap();
        assert!(csa.collateral_schedule(&[1.], &[5.], &bad).is_err());
    }
}
