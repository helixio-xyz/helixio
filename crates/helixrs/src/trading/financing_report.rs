//! USD position balances, market ladders and contractual scenarios.
use super::{
    AnyInstrument as I, Book, BookPnlError as Error, Column, Currency, CurveId, Date, Dimension,
    FinancingMargin, FinancingRisk, MarketContext, Portfolio, PricingError, Records, RiskAxis,
    RiskFrame, Trade,
};
use crate::instruments::repo::{Repo, RepoRate, RepoTerms};
use std::collections::BTreeMap;

const BP: f64 = 1e-4;
type Measures = BTreeMap<(&'static str, String, Option<Date>), f64>;

fn invalid(detail: impl Into<String>) -> Error {
    PricingError::MalformedDeclaration {
        product: "financing_report",
        detail: detail.into(),
    }
    .into()
}

fn repo(i: &I) -> Option<&Repo> {
    match i {
        I::Repo(r) => Some(r),
        I::OpenRepo(o) => Some(&o.repo),
        I::TriPartyRepo(t) => Some(&t.cash_leg),
        I::SecuritiesLoan(s) => Some(&s.loan),
        _ => None,
    }
}

fn market_risk(
    book: &Book,
    market: &MarketContext,
    bond: bool,
    out: &mut Measures,
) -> Result<(), Error> {
    use RiskAxis::{Credit, Fx, Rate, Repo, SecuritySpread};
    let (pv, risk) = book.risk_on(market).map_err(Error::Risk)?;
    if !bond {
        out.insert(("npv", String::new(), None), pv);
    }
    let frame = RiskFrame::new(&risk, pv, market);

    for axis in [Rate, Repo, Credit, SecuritySpread, Fx] {
        for (node, value) in frame.parallel_nodes(axis) {
            let measure = match (bond, axis) {
                (true, Rate) => "bond_dv01",
                (true, Credit) => "bond_cs01",
                (true, _) => continue,
                (_, Rate) if matches!(node.curve(), Some(CurveId::Projection(_))) => "funding_dv01",
                (_, Rate) => "discount_dv01",
                (_, Repo) => "repo_dv01",
                (_, Credit) => "cs01",
                (_, SecuritySpread) => "security_spread01",
                (_, Fx) => "fx_delta",
                _ => unreachable!(),
            };
            let curve = node
                .curve()
                .map_or_else(|| node.to_string(), ToString::to_string);
            *out.entry((measure, curve, node.date())).or_default() +=
                if axis == Fx { value } else { value * BP };
        }
    }
    flat_quotes(book, market, bond, out)
}

// FlatForward owns no AD parameters. Reprice its actual quoted rate under
// its own day count and compounding convention and report an undated row.
fn flat_quotes(
    book: &Book,
    market: &MarketContext,
    bond: bool,
    out: &mut Measures,
) -> Result<(), Error> {
    use super::Curve;
    const STEP: f64 = 1e-6;
    for (id, curve) in market.curves() {
        let Curve::Flat(flat) = curve.as_ref() else {
            continue;
        };
        let name = match &id {
            CurveId::Discount(_) if bond => "bond_dv01",
            CurveId::Discount(_) => "discount_dv01",
            CurveId::Projection(_) if !bond => "funding_dv01",
            CurveId::Repo(_) if !bond => "repo_dv01",
            _ => continue,
        };
        let price = |shift| -> Result<f64, Error> {
            let curve = Curve::Flat(
                flat.shifted_quote(shift)
                    .map_err(|e| invalid(e.to_string()))?,
            );
            let bumped = match &id {
                CurveId::Discount(key) => market.clone().with_discount(key.clone(), curve),
                CurveId::Projection(key) => market.clone().with_projection(key.clone(), curve),
                CurveId::Repo(key) => market.clone().with_repo_curve(key.clone(), curve),
                _ => unreachable!(),
            };
            Ok(book.npv_on(&bumped)?)
        };
        let change = (price(STEP)? - price(-STEP)?) * (BP / (2. * STEP));
        if change != 0. {
            out.insert((name, id.to_string(), None), change);
        }
    }
    Ok(())
}

fn underlying(t: &Trade, usd: Currency) -> Book {
    let mut b = Book::new().reporting_in(usd);
    let mut add = |bond: &crate::FixedRateBond,
                   nominal: f64,
                   issuer: Option<&crate::CreditCurveId>,
                   discount: Option<&crate::CollateralSpec>| {
        let mut i = issuer.map_or_else(|| bond.instrument(), |id| bond.issued_by(id.clone()));
        if let (I::Callable(c), Some(d)) = (&mut i, discount) {
            c.collateral = d.clone();
        }
        b.trades.push(Trade::new(
            t.id.clone(),
            i,
            t.quantity * nominal / bond.face,
        ));
    };
    match t.instrument.as_ref() {
        I::BondForward(f) => add(
            &f.bond,
            crate::core::sides::TradeSide::sign(f.position) * f.notional,
            f.knockout_issuer.as_ref(),
            Some(&f.collateral),
        ),
        I::BondTotalReturnSwap(s) => {
            for c in &s.basket.constituents {
                add(
                    &c.bond,
                    s.sign() * s.notional * c.weight,
                    c.issuer.as_ref(),
                    s.cross_currency.as_ref().map(|fx| &fx.bond_curve),
                );
            }
        }
        I::TriPartyRepo(r) => {
            for a in &r.allocation {
                add(&a.bond, r.cash_leg.sign() * a.face, None, None);
            }
        }
        i if repo(i).is_some() => {
            let r = repo(i).unwrap();
            add(
                &r.collateral,
                r.sign() * r.face,
                None,
                r.collateral_discount.as_ref(),
            );
        }
        I::AssetSwap(_) | I::CrossCurrencyAssetSwap(_) => {
            let s = match t.instrument.as_ref() {
                I::AssetSwap(s) => s.as_ref(),
                I::CrossCurrencyAssetSwap(s) => &s.package,
                _ => unreachable!(),
            };
            let sign = s.sign();
            b.trades.push(Trade::new(
                t.id.clone(),
                I::Callable(Box::new(s.bond.clone())),
                sign * t.quantity * s.notional / s.bond.bond.face,
            ));
        }
        _ => (),
    }
    b
}

// Hold face and initial dirty price fixed. Use a backward step at the upper bound.
fn contract_risk(
    t: &Trade,
    m: &MarketContext,
    usd: Currency,
    out: &mut Measures,
) -> Result<(), Error> {
    let base = out[&("npv", String::new(), None)];
    let mut record = |name: &'static str, i: &I, step: f64| -> Result<(), Error> {
        let change = (i.npv_in(m, usd)? * t.quantity - base) * step;
        out.insert((name, String::new(), None), change);
        Ok(())
    };
    let direction = |h: f64| if h + BP >= 1. { -1. } else { 1. };
    let mut i = (*t.instrument).clone();
    match &mut i {
        I::BondTotalReturnSwap(s) if s.trs_funding == crate::TrsFunding::PartiallyFunded => {
            if s.funding_notional.is_none() {
                let mut bumped = s.clone();
                let step = direction(s.haircut);
                bumped.haircut += step * BP;
                record("haircut01", &I::BondTotalReturnSwap(bumped), step)?;
            }
            s.funding_margin += BP;
        }
        I::EquityTotalReturnSwap(s) => s.funding_margin += BP,
        I::Repo(_) | I::OpenRepo(_) | I::TriPartyRepo(_) | I::SecuritiesLoan(_) => {
            let r = repo(&i).unwrap();
            let mut terms = r.terms.clone();
            match &mut terms.rate {
                RepoRate::Fixed(x) | RepoRate::Floating { spread: x, .. } => *x += BP,
            }
            let bumped = r
                .rebuild(terms, r.cash)
                .map_err(|e| invalid(e.to_string()))?;
            if matches!(i, I::Repo(_) | I::OpenRepo(_)) && r.haircut() >= 0. {
                let step = direction(r.haircut());
                let h = r.haircut() + step * BP;
                let mut terms = r.terms.clone();
                terms.margin_ratio = RepoTerms::resolve_margin_ratio(None, Some(h))
                    .map_err(|e| invalid(e.to_string()))?;
                let leg = r
                    .rebuild(terms, r.cash * r.terms.margin_ratio * (1. - h))
                    .map_err(|e| invalid(e.to_string()))?;
                let mut haircut = i.clone();
                *repo_mut(&mut haircut) = leg;
                record("haircut01", &haircut, step)?;
            }
            *repo_mut(&mut i) = bumped;
        }
        _ => return Ok(()),
    }
    record("funding_spread01", &i, 1.)
}

fn repo_mut(i: &mut I) -> &mut Repo {
    match i {
        I::Repo(r) => r,
        I::OpenRepo(o) => &mut o.repo,
        I::TriPartyRepo(t) => &mut t.cash_leg,
        I::SecuritiesLoan(s) => &mut s.loan,
        _ => unreachable!(),
    }
}

#[derive(Ord, PartialOrd, Eq, PartialEq, Default)]
struct Group {
    position: usize,
    book: String,
    counterparty: String,
    trade: String,
    product: String,
}

fn report(
    books: &[Book],
    market: &MarketContext,
    opening: Option<&MarketContext>,
    by: &str,
    parties: &BTreeMap<String, String>,
    margin: &FinancingMargin,
) -> Result<Records, Error> {
    if !matches!(
        by,
        "trade" | "book" | "counterparty" | "book_counterparty" | "total"
    ) {
        return Err(invalid(
            "by must be trade, book, counterparty, book_counterparty or total",
        ));
    }
    let day = market.as_of().ok_or(PricingError::Undated)?;
    let usd = Currency::new("USD").map_err(|e| invalid(e.to_string()))?;
    let mut owners = Vec::new();
    let mut positions = FinancingRisk(Vec::new());
    let mut counts = BTreeMap::new();
    for book in books {
        for t in book.financing_positions().0 {
            *counts.entry(t.id.clone()).or_insert(0usize) += 1;
            owners.push(book);
            positions.0.push(t);
        }
    }
    for (id, cp) in parties {
        if counts.get(id) != Some(&1) || cp.trim().is_empty() {
            return Err(invalid(format!(
                "unknown or ambiguous trade ID or empty counterparty for {id}"
            )));
        }
    }
    let balances = positions.on_with_margin(market, opening, margin)?;
    let products = balances.column("product").and_then(Column::text).unwrap();
    let mut groups = BTreeMap::<Group, Measures>::new();
    let mut row = 0;
    for (index, (book, t)) in owners.into_iter().zip(positions.0).enumerate() {
        let Some(t) = t.at(day) else { continue };
        let mut g = Group::default();
        if matches!(by, "trade" | "book" | "book_counterparty") {
            book.label(Dimension::Name)
                .unwrap_or_default()
                .clone_into(&mut g.book);
        }
        if matches!(by, "trade" | "counterparty" | "book_counterparty") {
            g.counterparty = parties
                .get(&t.id)
                .or_else(|| repo(&t.instrument)?.counterparty.as_ref())
                .cloned()
                .unwrap_or_default();
            if by != "trade" && g.counterparty.trim().is_empty() {
                return Err(invalid(format!("missing counterparty for {}", t.id)));
            }
        }
        if by == "trade" {
            g.position = index + 1;
            g.trade.clone_from(&t.id);
            g.product.clone_from(&products[row]);
        }
        let mut local = Measures::new();
        for (name, column) in &balances {
            if let Some(values) = column.numbers() {
                local.insert((name, String::new(), None), values[row]);
            }
        }
        row += 1;
        market_risk(&book.alone(&t, Some(usd)), market, false, &mut local)?;
        if !super::financing_risk::financing_ended(&t.instrument, day) {
            let bonds = underlying(&t, usd);
            if !bonds.trades.is_empty() {
                market_risk(&bonds, market, true, &mut local)?;
            }
            contract_risk(&t, market, usd, &mut local)?;
        }
        let totals = groups.entry(g).or_default();
        for (k, v) in local {
            *totals.entry(k).or_default() += v;
        }
    }
    records(groups, day)
}

fn records(groups: BTreeMap<Group, Measures>, day: Date) -> Result<Records, Error> {
    let [
        mut books,
        mut cps,
        mut trades,
        mut products,
        mut metrics,
        mut curves,
        mut tenors,
    ] = std::array::from_fn(|_| Vec::<String>::new());
    let (mut positions, mut dates, mut amounts) = (vec![], vec![], vec![]);
    for (g, rows) in groups {
        for ((measure, curve, date), amount) in rows {
            books.push(g.book.clone());
            cps.push(g.counterparty.clone());
            positions.push(f64::from(
                u32::try_from(g.position).map_err(|_| invalid("position index exceeds u32"))?,
            ));
            trades.push(g.trade.clone());
            products.push(g.product.clone());
            metrics.push(measure.to_owned());
            curves.push(curve);
            tenors.push(date.map_or_else(String::new, |d| format!("{}D", (d - day).get_days())));
            dates.push(date);
            amounts.push(amount);
        }
    }
    Ok(Records::new(vec![
        ("book", Column::Text(books)),
        ("counterparty", Column::Text(cps)),
        ("position", Column::Number(positions)),
        ("trade", Column::Text(trades)),
        ("product", Column::Text(products)),
        ("measure", Column::Text(metrics)),
        ("curve", Column::Text(curves)),
        ("date", Column::Date(dates)),
        ("tenor", Column::Text(tenors)),
        ("currency", Column::Text(vec!["USD".into(); amounts.len()])),
        ("value", Column::Number(amounts)),
    ]))
}

impl Book {
    /// USD balances and risk by trade, book, counterparty, book_counterparty or total.
    ///
    /// # Errors
    /// Requires a dated market, valid assignments and all underlying risk inputs.
    pub fn financing_report(
        &self,
        market: &MarketContext,
        opening: Option<&MarketContext>,
        by: &str,
        counterparties: &BTreeMap<String, String>,
        margin: &FinancingMargin,
    ) -> Result<Records, Error> {
        report(
            std::slice::from_ref(self),
            market,
            opening,
            by,
            counterparties,
            margin,
        )
    }
}

impl Portfolio {
    /// Combine USD financing balances and ladders across member books.
    ///
    /// # Errors
    /// As for [Book::financing_report]. Keyed overrides must be unique across books.
    pub fn financing_report(
        &self,
        market: &MarketContext,
        opening: Option<&MarketContext>,
        by: &str,
        counterparties: &BTreeMap<String, String>,
        margin: &FinancingMargin,
    ) -> Result<Records, Error> {
        report(self.books(), market, opening, by, counterparties, margin)
    }
}
