//! A tri-party repo: cash against a basket an agent allocates, in seven steps
//! — the Rust twin of `examples/python/financing/tri_party_repo.py`, step for
//! step on the same verbs.
//!
//! What it is: in a tri-party repo a custodian bank, the tri-party agent,
//! stands between the cash lender and the cash borrower. The two agree only
//! the cash, the term, the rate and a collateral schedule: the list of bonds
//! the lender will take and the haircut on each kind. The agent picks bonds
//! from the borrower's account to cover the cash, values them every day, tops
//! the basket up or releases the surplus, and passes coupons back.
//!
//! Convention: USD GC repo, same-day start, Act/360 interest repaid with the
//! principal at the far date. The cash is stated outright, not derived from
//! one bond's price. Each allocated bond counts at its dirty market value less
//! its haircut: a 2% haircut lets 100 of value cover 98 of cash. The trade is
//! financed on the schedule's own repo curve, here a spread over general
//! collateral (GC).
//!
//! What it shows: 1. the rates curve; 2. the GC repo curve and the schedule's
//! curve over it; 3. a reverse tri-party repo booked against three bonds;
//! 4. its cash leg, valued exactly as a plain repo's; 5. the basket's margin,
//! rebuilt by hand from the haircuts; 6. the repo side, the mirror of the
//! reverse; 7. an allocation the product refuses.
//!
//! Limitations: partial in this release. The basket is the allocation the
//! caller states: the agent's eligibility tests, concentration limits, daily
//! re-allocation and substitutions are not modelled, and the bonds are valued
//! on the discount curve, not at screen prices.
//!
//! Market: `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared market in
//! `src/lib.rs`. The term repo rates, the schedule's spread, the three bonds,
//! the haircuts and the trade's terms are made-up data for illustration, not a
//! market record.
//!
//! Run:  cargo run -p helixio-examples --example financing-tri_party_repo

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings, quote_sheet};
use helixrs::Currency;
use helixrs::Result;
use helixrs::statics::templates::repo::RepoTemplate;
use helixrs::{
    AnyInstrument, AnyTemplate, Curve, DayCountFraction, FixedRateBond, Frequency, MarketContext,
    RepoAmount, RepoMargin, RepoRate, RepoSide, RepoSpread, TriPartyAllocation, repo_margin,
    template,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record. USD GC term repo rates,
// simple Act/360 from today; a collateral schedule, "TRIPARTY-UST", financed
// 3bp over GC; and the basket the agent has allocated: three Treasury-like
// bonds as (issued, maturity, coupon, nominal, haircut). The schedule cuts a
// longer bond more, because its price moves more before a default is cured.
const GC_TERM_RATES: [(Date, f64); 4] = [
    (date(2026, 11, 3), 0.0393),
    (date(2026, 12, 2), 0.0389),
    (date(2027, 2, 2), 0.0381),
    (date(2027, 5, 3), 0.0372),
];
const SCHEDULE: &str = "TRIPARTY-UST";
const SCHEDULE_SPREAD: [(Date, f64); 1] = [(date(2027, 5, 3), 0.0003)];
const BASKET: [(Date, Date, f64, f64, f64); 3] = [
    (
        date(2024, 11, 15),
        date(2029, 11, 15),
        0.0350,
        20_000_000.0,
        0.01,
    ),
    (
        date(2024, 2, 15),
        date(2034, 2, 15),
        0.0400,
        18_000_000.0,
        0.02,
    ),
    (
        date(2021, 8, 15),
        date(2046, 8, 15),
        0.0450,
        15_000_000.0,
        0.05,
    ),
];
const CASH: f64 = 50_000_000.0;
const RATE: f64 = 0.0390;
const THREE_MONTHS: Date = date(2027, 2, 2);

/// Act/360 from the close.
fn accrual(day: Date) -> f64 {
    f64::from((day - MARKET_DATE).get_days()) / 360.0
}

/// The template and the basket, which every trade here shares.
struct Desk {
    gc_repo: AnyTemplate,
    allocation: Vec<TriPartyAllocation>,
}

impl Desk {
    fn template(&self) -> &RepoTemplate {
        let AnyTemplate::Repo(t) = &self.gc_repo else {
            unreachable!("a repo template")
        };
        t
    }

    /// Three months from the close on the template's calendar.
    fn end(&self) -> Result<Date> {
        Ok(self.template().end_after(MARKET_DATE, "3M".parse()?))
    }

    /// A tri-party repo on the GC template: the cash for three months at the
    /// agreed rate under the schedule, against `allocation`.
    fn tri_party_repo(
        &self,
        side: RepoSide,
        allocation: Vec<TriPartyAllocation>,
    ) -> Result<AnyInstrument> {
        let tri = self.gc_repo.tri_party_repo(
            side,
            MARKET_DATE,
            self.end()?,
            RepoRate::Fixed(RATE),
            CASH,
            SCHEDULE,
            allocation,
        )?;
        Ok(AnyInstrument::from(tri))
    }
}

// --- 1. Mark the rates curve ---------------------------------------------------
// Repo curves are marked as spreads over the SOFR OIS discount curve, the
// overnight secured rate's own curve. The basket's bonds are valued on it too.
fn mark_the_rates() -> Result<MarketContext> {
    let rates = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    println!("rates: {:?}", &rates.contents()[..2]);
    Ok(rates)
}

// --- 2. The GC curve and the schedule's curve ------------------------------------
// GC is fitted to the desk's term rates and bound under the currency, the key
// every USD repo falls back to. The schedule's curve is bound under the
// schedule's own name as a spread over GC, so it moves with GC and the desk
// marks only the 3bp. A tri-party repo looks for its schedule first.
fn repo_curves(rates: &MarketContext) -> Result<MarketContext> {
    let (discount, _) = rates
        .curve(&"discount(USD)".parse()?)
        .expect("the USD discount curve");
    let quotes: Vec<(Date, f64)> = GC_TERM_RATES.iter().map(|&(d, r)| (d, r)).collect();
    let gc =
        RepoSpread::from_term_rates(&discount.view::<f64>(), &quotes, DayCountFraction::Act360)?;
    let pillars: Vec<(Date, f64)> = SCHEDULE_SPREAD.iter().map(|&(d, s)| (d, s)).collect();
    let spread = RepoSpread::new(MARKET_DATE, &pillars, DayCountFraction::Act360)?;
    let market = rates
        .clone()
        .with_repo_spread("USD", Curve::RepoSpread(gc), "discount(USD)".parse()?)
        .with_repo_spread(SCHEDULE, Curve::RepoSpread(spread), "repo(USD)".parse()?);
    let three = THREE_MONTHS;
    let schedule_rate = (1.0 / market.repo_discount(SCHEDULE, three)? - 1.0) / accrual(three);
    let base = market
        .repo_base(SCHEDULE)
        .map_or_default(ToString::to_string);
    println!(
        "repo({SCHEDULE}) over {base}; 3M GC 3.8100%, schedule {:.4}%",
        schedule_rate * 100.0
    );
    assert_eq!(base, "repo(USD)");
    assert!(
        (schedule_rate - (0.0381 + 0.0003)).abs() < 1e-12,
        "spreads add in simple-rate space"
    );
    Ok(market)
}

// --- 3. A reverse tri-party repo ---------------------------------------------------
// The desk lends 50 million for three months at 3.90% under the schedule: a
// reverse repo, cash out today and back with interest in February. The agent
// has allocated three bonds, each with its own nominal and haircut. The trade
// names no single bond and no price: the cash is the cash.
fn reverse_tri_party(desk: &Desk) -> Result<AnyInstrument> {
    let tri = desk.tri_party_repo(RepoSide::ReverseRepo, desk.allocation.clone())?;
    println!(
        "{} against {} bonds, dates {:?}",
        tri.product_name(),
        desk.allocation.len(),
        tri.contract_dates()
    );
    assert_eq!(tri.product_name(), "TriPartyRepo");
    assert!(tri.contract_dates().contains(&("end", THREE_MONTHS)));
    Ok(tri)
}

// --- 4. The cash leg is a plain repo's ----------------------------------------------
// The value is the cash leg alone: 50 million out, 50 million plus interest
// back, discounted on the schedule's repo curve. A plain repo for the same
// cash, dates and rate, financed on the same key, is worth exactly the same,
// whichever bond stands behind it. Lending at 3.90% when the schedule trades
// at 3.84% is worth about six basis points of a quarter's interest.
fn cash_leg(desk: &Desk, tri: &AnyInstrument, market: &MarketContext) -> Result<()> {
    let end = desk.end()?;
    let plain = desk
        .gc_repo
        .repo(
            RepoSide::ReverseRepo,
            MARKET_DATE,
            end,
            RepoRate::Fixed(RATE),
            desk.allocation[0].bond.clone(),
            RepoAmount::Cash(CASH),
            100.0,
            1.0,
        )?
        .financed_on(SCHEDULE);
    let plain = AnyInstrument::from(plain);
    let repaid = CASH * (1.0 + RATE * accrual(end));
    let by_hand = repaid * market.repo_discount(SCHEDULE, end)? - CASH;
    let value = tri.npv(market)?;
    println!(
        "tri-party {value:.2}, plain repo {:.2}, by hand {by_hand:.2}",
        plain.npv(market)?
    );
    assert_eq!(value, plain.npv(market)?);
    assert!((value - by_hand).abs() < 1e-6 && value > 0.0);
    let table = tri.cashflow_records(market)?;
    let amounts = table["amount"].numbers().expect("numbers");
    let paid = table["payment_date"].dates().expect("dates");
    println!(
        "  out {:.2} on {}, back {:.2} on {}",
        amounts[0],
        paid[0].expect("a payment date"),
        amounts[1],
        paid[1].expect("a payment date")
    );
    assert!(amounts[0] == CASH && (amounts[1] - repaid).abs() < 1e-6);
    Ok(())
}

// --- 5. The basket's margin -----------------------------------------------------------
// The margin position sets the basket against the exposure, the cash plus the
// interest accrued so far (none yet, on the first day). Each bond is worth its
// dirty value on the curve, and covers that value less its haircut. What the
// lender requires is the exposure plus the haircuts; the excess is what the
// agent could release. The basket's haircut is the value-weighted one.
fn basket_margin(desk: &Desk, tri: &AnyInstrument, market: &MarketContext) -> Result<RepoMargin> {
    let margin = repo_margin(tri, market, None)?;
    let holdings = helixrs::tri_party_allocation(tri, market)?;
    let gross = holdings["collateral_value"]
        .numbers()
        .expect("gross values");
    let net = holdings["eligible_value"]
        .numbers()
        .expect("eligible values");
    assert!((gross.iter().sum::<f64>() - margin.collateral_value).abs() < 1e-6);
    assert!((net.iter().sum::<f64>() - margin.exposure - margin.excess).abs() < 1e-6);
    let (mut value, mut eligible) = (0.0, 0.0);
    for held in &desk.allocation {
        let worth = held.face * held.bond.instrument().npv(market)? / 100.0;
        let covers = worth * (1.0 - held.haircut);
        println!(
            "  {}: worth {worth:.2}, haircut {:.0}%, covers {covers:.2}",
            held.bond.maturity(),
            held.haircut * 100.0
        );
        value += worth;
        eligible += covers;
    }
    println!(
        "exposure {:.2}, collateral {:.2}, required {:.2}, excess {:.2}, haircut {:.6}",
        margin.exposure, margin.collateral_value, margin.required, margin.excess, margin.haircut
    );
    assert_eq!(margin.exposure, CASH);
    assert!((margin.collateral_value - value).abs() < 1e-6);
    assert!((margin.required - (CASH + value - eligible)).abs() < 1e-6);
    assert!((margin.excess - (eligible - CASH)).abs() < 1e-6 && margin.excess > 0.0);
    assert!((margin.haircut - (1.0 - eligible / value)).abs() < 1e-12);
    Ok(margin)
}

// --- 6. The repo side ---------------------------------------------------------------------
// The cash borrower's trade is the same contract seen from the other side:
// cash in today, cash and interest out in February. Its value is the
// reverse's with the sign turned, and the basket it has posted is the same
// basket, with the same excess to ask back.
fn repo_side(
    desk: &Desk,
    tri: &AnyInstrument,
    margin: RepoMargin,
    market: &MarketContext,
) -> Result<()> {
    let borrowed = desk.tri_party_repo(RepoSide::Repo, desk.allocation.clone())?;
    println!(
        "repo {:.2}, reverse {:.2}",
        borrowed.npv(market)?,
        tri.npv(market)?
    );
    assert_eq!(borrowed.npv(market)?, -tri.npv(market)?);
    assert_eq!(repo_margin(&borrowed, market, None)?, margin);
    Ok(())
}

// --- 7. An allocation the product refuses ---------------------------------------------------
// A tri-party repo with nothing allocated is an unsecured loan, not a repo, so
// the booking is refused with a reason, not valued as if it were covered.
fn refused_allocation(desk: &Desk) {
    let refused = desk
        .tri_party_repo(RepoSide::ReverseRepo, Vec::new())
        .expect_err("an empty allocation was booked");
    println!("refused: {refused}");
    assert!(refused.to_string().contains("needs an allocation"));
}

fn main() -> Result<()> {
    let allocation = BASKET
        .iter()
        .map(|&(issued, maturity, coupon, nominal, haircut)| {
            Ok(TriPartyAllocation {
                bond: FixedRateBond::bullet(
                    Currency::USD,
                    issued,
                    maturity,
                    coupon,
                    Frequency::SemiAnnual,
                    DayCountFraction::ActActIcma,
                    100.0,
                )?,
                face: nominal,
                haircut,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let desk = Desk {
        gc_repo: template("USD-GC-REPO")?,
        allocation,
    };
    let rates = mark_the_rates()?;
    let market = repo_curves(&rates)?;
    let tri = reverse_tri_party(&desk)?;
    cash_leg(&desk, &tri, &market)?;
    let margin = basket_margin(&desk, &tri, &market)?;
    repo_side(&desk, &tri, margin, &market)?;
    refused_allocation(&desk);
    Ok(())
}
