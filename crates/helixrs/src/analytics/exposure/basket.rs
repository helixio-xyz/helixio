//! Collateral delivery with disjoint concentration groups.
mod optimization;
use super::{CollateralPath, ExposureProfile, MarginAgreement, Position};
use crate::market::frame::{Column, Records};
use std::collections::{BTreeMap, BTreeSet};

/// A deliverable asset. Costs are annual decimal net carrying costs per
/// gross market value, observed at time zero and each call grid point.
#[derive(Clone, Debug)]
pub struct CollateralAsset {
    name: String,
    path: CollateralPath,
    costs: Vec<f64>,
    limit: f64,
    inventory: Option<f64>,
    group: Option<String>,
    switching_fee: f64,
    lot_size: Option<f64>,
}

impl CollateralAsset {
    /// Limit is a fraction of eligible target value. Inventory caps physical
    /// units. The same constraints apply to either posting party.
    /// # Errors
    /// Rejects invalid identifiers, grids, costs, limits or inventory.
    pub fn new(
        name: String,
        path: CollateralPath,
        costs: Vec<f64>,
        limit: f64,
        inventory: Option<f64>,
        group: Option<String>,
    ) -> Result<Self, &'static str> {
        if name.trim().is_empty() || group.as_ref().is_some_and(|g| g.trim().is_empty()) {
            return Err("asset and group names must be nonempty");
        }
        if !(0.0..=1.).contains(&limit) || inventory.is_some_and(|x| !x.is_finite() || x < 0.) {
            return Err("expected an asset limit in [0,1] and nonnegative finite inventory");
        }
        if costs.len() != path.prices.len()
            || costs
                .iter()
                .enumerate()
                .any(|(i, c)| !(*c / (1. - path.haircuts[i])).is_finite() || path.eligible(i) <= 0.)
        {
            return Err(
                "supply finite costs and positive eligible prices at time zero and each observation",
            );
        }
        Ok(Self {
            name,
            path,
            costs,
            limit,
            inventory,
            group,
            switching_fee: 0.,
            lot_size: None,
        })
    }

    /// Charge a decimal fee on gross transfers and optionally require whole lots.
    /// # Errors
    /// Rejects invalid fees, invalid lots and unit accrual on whole lots.
    pub fn with_delivery_terms(
        mut self,
        switching_fee: f64,
        lot_size: Option<f64>,
    ) -> Result<Self, &'static str> {
        if !switching_fee.is_finite() || switching_fee < 0. {
            return Err("switching fee must be finite and nonnegative");
        }
        if let Some(size) = lot_size {
            if (0..self.costs.len()).any(|i| {
                let value = size * self.path.eligible(i);
                !value.is_finite() || value <= 0.
            }) {
                return Err("lot size must give a finite positive eligible value");
            }
            if self.path.rates.iter().any(|&r| r != 0.) {
                return Err("whole lots require zero unit remuneration");
            }
        }
        self.switching_fee = switching_fee;
        self.lot_size = lot_size;
        Ok(self)
    }
}

/// Eligible collateral for one scenario. A new allocation minimizes the
/// projected carry plus one-time transfer fees.
#[derive(Clone, Debug)]
pub struct CollateralBasket {
    assets: Vec<CollateralAsset>,
    limits: BTreeMap<String, f64>,
    substitute: bool,
    holding_years: f64,
}

impl CollateralBasket {
    /// With substitution disabled, retain feasible existing positions before
    /// filling the rest by cost. Ties use input order.
    /// # Errors
    /// Rejects empty baskets, duplicate names, grid mismatches and invalid groups.
    pub fn new(
        assets: Vec<CollateralAsset>,
        limits: BTreeMap<String, f64>,
        substitute: bool,
    ) -> Result<Self, &'static str> {
        let Some(first) = assets.first() else {
            return Err("empty collateral basket");
        };
        let mut names = BTreeSet::new();
        for asset in &assets {
            if !names.insert(&asset.name) {
                return Err("duplicate collateral asset");
            }
            if asset.path.prices.len() != first.path.prices.len() {
                return Err("collateral grids must match");
            }
        }
        for (group, limit) in &limits {
            if !(0.0..=1.).contains(limit)
                || !assets.iter().any(|a| a.group.as_ref() == Some(group))
            {
                return Err("each group limit must reference an asset group and be in [0,1]");
            }
        }
        Ok(Self {
            assets,
            limits,
            substitute,
            holding_years: 1.,
        })
    }

    /// Set the carry horizon for each allocation decision (default one year).
    /// # Errors
    /// Rejects nonpositive or nonfinite horizons.
    pub fn with_holding_years(mut self, years: f64) -> Result<Self, &'static str> {
        if !years.is_finite() || years <= 0. {
            return Err("holding years must be finite and positive");
        }
        self.holding_years = years;
        Ok(self)
    }

    // Asset caps nested in disjoint group caps admit a greedy fill. Every
    // extra unit has constant marginal cost until one of its caps binds.
    fn allocation(&self, i: usize, target: f64, current: &[f64]) -> Result<Vec<f64>, &'static str> {
        let required = target.abs();
        if !target.is_finite() {
            return Err("invalid collateral target");
        }
        let mut amounts = vec![0.; self.assets.len()];
        if required == 0. {
            return Ok(amounts);
        }
        if self
            .assets
            .iter()
            .any(|a| a.lot_size.is_some() || a.switching_fee > 0.)
        {
            return self.optimize(i, target, current);
        }
        let cost = |a: &CollateralAsset| a.costs[i] / (1. - a.path.haircuts[i]);
        let mut order: Vec<_> = self.assets.iter().enumerate().collect();
        order.sort_by(|(_, a), (_, b)| cost(a).total_cmp(&cost(b)));
        let mut available: BTreeMap<_, _> =
            self.limits.iter().map(|(g, l)| (g, required * l)).collect();
        let mut remaining = required;
        for retain in [true, false] {
            if retain && (self.substitute || current.is_empty()) {
                continue;
            }
            for &(j, a) in &order {
                let price = a.path.eligible(i);
                let mut cap = (required * a.limit).min(a.inventory.map_or(required, |u| u * price));
                if retain {
                    cap = cap.min((current[j] * target.signum() * price).max(0.));
                }
                let mut fill = remaining.min((cap - amounts[j]).max(0.));
                if let Some(left) = a.group.as_ref().and_then(|g| available.get_mut(g)) {
                    fill = fill.min(*left);
                    *left -= fill;
                }
                amounts[j] += fill;
                remaining -= fill;
            }
        }
        if remaining > required * 1e-12 {
            return Err("insufficient collateral inventory or concentration capacity");
        }
        for (x, a) in amounts.iter_mut().zip(&self.assets) {
            *x = *x * target.signum() / a.path.eligible(i);
            if !x.is_finite() {
                return Err("collateral quantity overflow");
            }
        }
        Ok(amounts)
    }
}

impl MarginAgreement {
    fn basket_values(
        &self,
        times: &[f64],
        values: &[f64],
        basket: &CollateralBasket,
        mut emit: impl FnMut(&str, [f64; 13]),
    ) -> Result<Vec<f64>, &'static str> {
        self.validate()?;
        let assets = &basket.assets;
        if times.len() != values.len() || times.len() != assets[0].path.rates.len() {
            return Err("expected matching time, value and collateral grids");
        }
        let mut positions: Vec<_> = basket
            .allocation(0, self.initial_balance, &[])?
            .into_iter()
            .map(Position::new)
            .collect();
        let mut prev = 0.;
        let mut net = Vec::with_capacity(times.len());
        let mut rows = Vec::with_capacity(assets.len());
        for (i, (&t, &value)) in times.iter().zip(values).enumerate() {
            if !t.is_finite() || t <= prev || !value.is_finite() {
                return Err("expected increasing positive times and finite values");
            }
            let k = i + 1;
            for (p, a) in positions.iter_mut().zip(assets) {
                p.advance(i, self.settlement_lag, a.path.rates[i] * (t - prev))?;
            }
            prev = t;
            let committed: Vec<_> = positions.iter().map(|p| p.units + p.pending).collect();
            let desired = if i.is_multiple_of(self.call_every) {
                let total: f64 = committed
                    .iter()
                    .zip(assets)
                    .map(|(q, a)| q * a.path.eligible(k))
                    .sum();
                let target = self.target(value);
                // MTA applies to net value. A substitution can be self-financing.
                let amount = if (target - total).abs() < self.minimum_transfer {
                    total
                } else {
                    target
                };
                Some(basket.allocation(k, amount, &committed)?)
            } else {
                None
            };
            rows.clear();
            let mut closeout = 0.;
            for (j, (p, a)) in positions.iter_mut().zip(assets).enumerate() {
                let call = desired.as_ref().map_or(0., |q| q[j] - committed[j]);
                let frozen = p.transfer(self, call);
                let price = a.path.prices[k];
                let eligible = a.path.eligible(k);
                closeout += frozen * eligible;
                let row = [
                    t,
                    call * eligible,
                    call,
                    p.units,
                    p.units * price,
                    p.units * eligible,
                    p.earned * price,
                    p.pending,
                    frozen * eligible,
                    (p.units + p.pending) * eligible,
                    p.units.abs() * price * a.costs[k],
                    0.,
                    call.abs() * price * a.switching_fee,
                ];
                if !row.iter().all(|x| x.is_finite()) || !p.settled[i].is_finite() {
                    return Err("non-finite collateral position");
                }
                rows.push(row);
            }
            let residual = value - closeout;
            if !residual.is_finite() {
                return Err("non-finite basket exposure");
            }
            net.push(residual);
            for (a, row) in assets.iter().zip(&mut rows) {
                row[11] = residual;
                emit(&a.name, *row);
            }
        }
        Ok(net)
    }

    /// One row per asset per observation. Portfolio net is repeated across
    /// assets. Annual cost is the settled gross holding times net carry.
    /// # Errors
    /// Rejects invalid paths, invalid terms or an infeasible allocation.
    pub fn basket_schedule(
        &self,
        times: &[f64],
        values: &[f64],
        basket: &CollateralBasket,
    ) -> Result<Records, &'static str> {
        let mut names = vec![];
        let mut columns: [Vec<f64>; 13] = std::array::from_fn(|_| vec![]);
        self.basket_values(times, values, basket, |name, row| {
            names.push(name.to_owned());
            for (col, x) in columns.iter_mut().zip(row) {
                col.push(x);
            }
        })?;
        let mut result = vec![("asset", Column::Text(names))];
        result.extend(
            [
                "years",
                "call",
                "call_units",
                "units",
                "market_value",
                "balance",
                "remuneration",
                "pending_units",
                "closeout_collateral",
                "committed",
                "annual_cost",
                "portfolio_net",
                "switching_cost",
            ]
            .into_iter()
            .zip(columns.map(Column::Number)),
        );
        Ok(Records::new(result))
    }

    /// Apply asset substitution and margin to each netting-set scenario.
    /// # Errors
    /// Rejects invalid schedules, path counts, weights or quantiles.
    pub fn basket_profile(
        &self,
        times: &[f64],
        paths: &[Vec<f64>],
        baskets: &[CollateralBasket],
        weights: Option<&[f64]>,
        quantile: f64,
    ) -> Result<ExposureProfile, &'static str> {
        if paths.len() != baskets.len() {
            return Err("expected one basket per exposure path");
        }
        let net = paths
            .iter()
            .zip(baskets)
            .map(|(p, b)| self.basket_values(times, p, b, |_, _| {}))
            .collect::<Result<Vec<_>, _>>()?;
        ExposureProfile::new(times, &net, weights, quantile)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str, cost: f64) -> CollateralAsset {
        CollateralAsset::new(
            name.into(),
            CollateralPath::new(vec![1.; 4], None, None).unwrap(),
            vec![cost; 4],
            1.,
            None,
            None,
        )
        .unwrap()
    }

    #[test]
    fn whole_lots_avoid_expensive_fractional_remainders() {
        let six = asset("six", 0.).with_delivery_terms(0., Some(6.)).unwrap();
        let five = asset("five", 0.01)
            .with_delivery_terms(0., Some(5.))
            .unwrap();
        let basket =
            CollateralBasket::new(vec![six, five, asset("cash", 0.1)], BTreeMap::new(), true)
                .unwrap();
        assert_eq!(basket.allocation(1, -10., &[]).unwrap(), [0., -10., 0.]);
        assert_eq!(basket.allocation(1, 11., &[]).unwrap(), [6., 5., 0.]);
    }

    #[test]
    fn switching_charges_both_sides_once() {
        let a = asset("a", 0.015).with_delivery_terms(0.003, None).unwrap();
        let b = asset("b", 0.01).with_delivery_terms(0.003, None).unwrap();
        let basket = CollateralBasket::new(vec![a, b], BTreeMap::new(), true).unwrap();
        let held = [100., 0.];
        assert_eq!(basket.allocation(1, 100., &held).unwrap(), held);
        let long = basket.with_holding_years(2.).unwrap();
        assert_eq!(long.allocation(1, 100., &held).unwrap(), [0., 100.]);
    }

    #[test]
    fn inventory_and_concentration_apply_to_both_posting_directions() {
        let mut a = asset("a", 0.01);
        a.inventory = Some(25.);
        let mut b = asset("b", 0.02);
        a.group = Some("issuer".into());
        b.group = a.group.clone();
        let mut c = asset("c", 0.03);
        c.limit = 0.3;
        let basket = CollateralBasket::new(
            vec![a, b, c, asset("d", 0.04)],
            BTreeMap::from([("issuer".into(), 0.6)]),
            true,
        )
        .unwrap();
        for sign in [1., -1.] {
            assert_eq!(
                basket.allocation(1, 100. * sign, &[]).unwrap(),
                [25., 35., 30., 10.].map(|x| x * sign)
            );
        }
    }

    #[test]
    fn substitution_is_independent_of_net_margin_call() {
        let mut a = asset("a", 0.01);
        a.costs[2] = 0.04;
        let mut basket =
            CollateralBasket::new(vec![a, asset("b", 0.02)], BTreeMap::new(), true).unwrap();
        let agreement = MarginAgreement {
            minimum_transfer: 10.,
            settlement_lag: 1,
            margin_period: 1,
            ..Default::default()
        };
        let rows = agreement
            .basket_schedule(&[1., 2., 3.], &[100., 103., 100.], &basket)
            .unwrap();
        assert_eq!(
            rows["call"].numbers().unwrap(),
            &[100., 0., -100., 100., 100., -100.]
        );
        assert_eq!(
            rows["units"].numbers().unwrap(),
            &[0., 0., 100., 0., 0., 100.]
        );
        assert_eq!(
            rows["closeout_collateral"].numbers().unwrap(),
            &[0., 0., 0., 0., 100., 0.]
        );
        basket.substitute = false;
        assert_eq!(
            basket.allocation(2, 100., &[100., 0.]).unwrap(),
            vec![100., 0.]
        );
    }

    #[test]
    fn haircut_changes_ranking_and_infeasible_limits_are_errors() {
        let mut a = asset("a", 0.01);
        a.path.haircuts[1] = 0.6;
        let b = asset("b", 0.02);
        let mut basket = CollateralBasket::new(vec![a, b], BTreeMap::new(), true).unwrap();
        assert_eq!(basket.allocation(1, 100., &[]).unwrap(), [0., 100.]);
        for a in &mut basket.assets {
            a.limit = 0.4;
        }
        assert!(basket.allocation(1, 100., &[]).is_err());
    }
}
