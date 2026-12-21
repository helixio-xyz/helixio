//! Branch on fractional lot counts. Each continuous relaxation has at most
//! two marginal costs per asset because retaining units saves the return fee.
use super::CollateralBasket;

struct Segment {
    index: usize,
    end: f64,
    retain: bool,
    cost: f64,
}

type Bounds = Vec<(f64, f64)>;

impl CollateralBasket {
    // All bounds and segment endpoints are unsigned eligible values.
    fn relax(&self, required: f64, bounds: &Bounds, segments: &[Segment]) -> Option<Vec<f64>> {
        let mut room: std::collections::BTreeMap<_, _> =
            self.limits.iter().map(|(g, l)| (g, required * l)).collect();
        let mut remaining = required;
        let mut values = Vec::with_capacity(bounds.len());
        let tol = required * 1e-12;
        for (a, &(low, high)) in self.assets.iter().zip(bounds) {
            remaining -= low;
            if low > high || remaining < -tol {
                return None;
            }
            if let Some(left) = a.group.as_ref().and_then(|g| room.get_mut(g)) {
                *left -= low;
                if *left < -tol {
                    return None;
                }
            }
            values.push(low);
        }
        for s in segments {
            let j = s.index;
            let mut fill = remaining.min(s.end.min(bounds[j].1) - values[j]).max(0.);
            if let Some(left) = self.assets[j].group.as_ref().and_then(|g| room.get_mut(g)) {
                fill = fill.min(left.max(0.));
                *left -= fill;
            }
            values[j] += fill;
            remaining -= fill;
        }
        (remaining <= tol).then_some(values)
    }

    pub(super) fn optimize(
        &self,
        i: usize,
        target: f64,
        current: &[f64],
    ) -> Result<Vec<f64>, &'static str> {
        let required = target.abs();
        let sign = target.signum();
        let mut bounds = vec![];
        let mut segments = vec![];
        let mut terms = vec![];
        for (j, a) in self.assets.iter().enumerate() {
            let price = a.path.eligible(i);
            let cap = (required * a.limit).min(a.inventory.map_or(required, |u| u * price));
            bounds.push((0., cap));
            let held = current.get(j).copied().unwrap_or_default() * sign * price;
            let factor = 1. - a.path.haircuts[i];
            let fee = if current.is_empty() {
                0.
            } else {
                a.switching_fee / factor
            };
            let carry = a.costs[i] * self.holding_years / factor;
            terms.push((held, carry, fee));
            if held > 0. {
                segments.push(Segment {
                    index: j,
                    end: held,
                    retain: !self.substitute,
                    cost: carry - fee,
                });
            }
            segments.push(Segment {
                index: j,
                end: cap,
                retain: false,
                cost: carry + fee,
            });
        }
        segments.sort_by(|a, b| {
            b.retain
                .cmp(&a.retain)
                .then_with(|| a.cost.total_cmp(&b.cost))
        });
        let mut stack = vec![bounds];
        let mut best = None;
        let mut score = (f64::INFINITY, f64::INFINITY);
        let mut visited = 0;
        while let Some(node) = stack.pop() {
            visited += 1;
            if visited > 100_000 {
                return Err("collateral lot search exceeded 100000 nodes");
            }
            let Some(mut values) = self.relax(required, &node, &segments) else {
                continue;
            };
            let mut candidate = (0., 0.);
            for (&x, &(held, carry, fee)) in values.iter().zip(&terms) {
                if !self.substitute {
                    candidate.0 -= x.min(held.max(0.));
                }
                candidate.1 += x * carry + (x - held).abs() * fee;
            }
            if !candidate.1.is_finite() {
                return Err("collateral cost overflow");
            }
            if candidate >= score {
                continue;
            }
            if !self.branch(i, sign, &mut values, node, &mut stack)? {
                score = candidate;
                best = Some(values);
            }
        }
        best.ok_or("insufficient collateral capacity for exact delivery under lot constraints")
    }

    // Split the first off-lot position into two disjoint ranges. If all
    // positions are integral, the relaxation already solves this node.
    fn branch(
        &self,
        i: usize,
        sign: f64,
        values: &mut [f64],
        mut node: Bounds,
        stack: &mut Vec<Bounds>,
    ) -> Result<bool, &'static str> {
        for (j, a) in self.assets.iter().enumerate() {
            let price = a.path.eligible(i);
            values[j] = sign * values[j] / price;
            if !values[j].is_finite() {
                return Err("collateral quantity overflow");
            }
            if let Some(size) = a.lot_size {
                let count = values[j].abs() / size;
                if count >= 4_503_599_627_370_496. {
                    return Err("lot count exceeds numeric precision");
                }
                if (count - count.round()).abs()
                    <= (8. * f64::EPSILON * count).max(count.min(1.) * 1e-12)
                {
                    values[j] = sign * count.round() * size;
                    continue;
                }
                let low = count.floor() * size * price;
                let high = count.ceil() * size * price;
                if low >= node[j].1 || high <= node[j].0 {
                    return Err("insufficient lot precision");
                }
                if high <= node[j].1 {
                    let mut upper = node.clone();
                    upper[j].0 = high;
                    stack.push(upper);
                }
                node[j].1 = low;
                stack.push(node);
                return Ok(true);
            }
        }
        Ok(false)
    }
}
