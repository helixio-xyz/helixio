use super::*;

use crate::products::{PyBasketRow, PyBondFuture, bond_future, bond_future_position};
use crate::vocab::Named;
use helixrs::statics::templates::repo::RepoTemplate;
use helixrs::{
    BondFuturePosition, CouponTreatment, Deliverable, LoanSide, OpenRepo, Repo, RepoRate, RepoSide,
    RepoTerms, SecuritiesLoan, TriPartyAllocation, TriPartyRepo,
};

/// The general-collateral repo template both surfaces draft on.
fn gc_template() -> RepoTemplate {
    match registry::template("USD-GC-REPO").expect("registered") {
        AnyTemplate::Repo(t) => t,
        _ => panic!("USD-GC-REPO is a repo template"),
    }
}

/// The repo family the bare repo leaves out — an open repo, a tri-party repo,
/// a securities loan against cash and against securities, and a bond futures
/// position — drafted through the binding, valued (and, where the trade has
/// one, quoted and margined) exactly as the core trade built from the same
/// template and arguments on the same market.
#[test]
pub(super) fn repos_and_futures_match_the_core() {
    let val = d(2026, 7, 1);
    let dates = [
        val + jiff::Span::new().days(730),
        val + jiff::Span::new().days(4380),
    ];
    let bond = PyFixedRateBond::new(
        "USD",
        d(2025, 5, 15),
        d(2033, 8, 15),
        0.04,
        fq("SemiAnnual"),
        dc("ACT/ACT.ICMA"),
        100.0,
    )
    .expect("well formed");
    let other = PyFixedRateBond::new(
        "USD",
        d(2024, 11, 15),
        d(2034, 11, 15),
        0.0425,
        fq("SemiAnnual"),
        dc("ACT/ACT.ICMA"),
        100.0,
    )
    .expect("well formed");
    let m = PyMarket::new(Some(val))
        .with_discount("USD", &py_flat(val, 0.042, &dates), None)
        .expect("a currency")
        .with_repo_curve("UST-5Y", &py_flat(val, 0.03, &dates))
        .expect("the curve is as of the market")
        .with_repo_curve("TRI-IG", &py_flat(val, 0.036, &dates))
        .expect("the curve is as of the market")
        .with_repo_curve("USD", &py_flat(val, 0.038, &dates))
        .expect("the curve is as of the market");
    let c = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(core_flat(val, 0.042, &dates)),
        )
        .with_repo_curve("UST-5Y", Arc::new(core_flat(val, 0.03, &dates)))
        .with_repo_curve("TRI-IG", Arc::new(core_flat(val, 0.036, &dates)))
        .with_repo_curve("USD", Arc::new(core_flat(val, 0.038, &dates)));
    let t = gc_template();
    let gc = template_by_code("USD-GC-REPO").expect("registered");

    // An open repo, started before the valuation: valued and quoted as the
    // repo ending on the next business day.
    let start = d(2026, 6, 24);
    let py_open = gil(|py| {
        let end = pyo3::types::PyString::new(py, "open").into_any();
        gc.repo(
            start,
            &end,
            Named::parsed("reverse"),
            &bond,
            99.5,
            Some(0.021),
            None,
            Some(10_000_000.0),
            None,
            Some(1.02),
            None,
            crate::vocab::Named::parsed("classic"),
            Some("UST-5Y"),
            None,
            None,
            None,
            None,
            None,
            None,
            false,
        )
    })
    .expect("drafts");
    let placeholder = t.end_after(start, "1D".parse().expect("a period"));
    let terms = RepoTerms::from_template(
        &t,
        RepoSide::ReverseRepo,
        start,
        placeholder,
        RepoRate::Fixed(0.021),
        1.02,
    )
    .expect("terms");
    let booked = Repo::new(
        terms,
        bond.inner.clone(),
        helixrs::RepoAmount::Nominal(10_000_000.0),
        99.5,
    )
    .expect("built")
    .with_coupons(CouponTreatment::Classic)
    .financed_on("UST-5Y");
    let core_open = OpenRepo::new(booked, t.calendar.name()).expect("held open");
    assert_eq!(py_npv(&py_open, &m), core_npv(&core_open, &c));
    assert_eq!(py_par(&py_open, &m), core_par(&core_open, &c));

    // A tri-party repo: cash lent against a two-bond allocation under the
    // schedule's repo curve, margined net of its haircuts.
    let (start, end) = (d(2026, 7, 2), d(2026, 10, 2));
    let py_tri = gil(|py| {
        let end = crate::to_python(py, end)
            .expect("convert test input")
            .into_bound(py);
        let first = pyo3::Bound::new(py, bond.clone())?;
        let second = pyo3::Bound::new(py, other.clone())?;
        gc.tri_party_repo(
            start,
            &end,
            Named::parsed("reverse"),
            25_000_000.0,
            "TRI-IG",
            vec![
                (first.borrow(), 15_000_000.0, 0.02),
                (second.borrow(), 12_000_000.0, 0.03),
            ],
            Some(0.0215),
            None,
            Some(vec![d(2026, 8, 3)]),
            Some(Named::parsed("net_cash")),
        )
    })
    .expect("drafts");
    let terms = RepoTerms::from_template(
        &t,
        RepoSide::ReverseRepo,
        start,
        end,
        RepoRate::Fixed(0.0215),
        1.0,
    )
    .expect("terms");
    let mut core_tri = TriPartyRepo::new(
        terms,
        25_000_000.0,
        "TRI-IG",
        vec![
            TriPartyAllocation {
                bond: bond.inner.clone(),
                face: 15_000_000.0,
                haircut: 0.02,
            },
            TriPartyAllocation {
                bond: other.inner.clone(),
                face: 12_000_000.0,
                haircut: 0.03,
            },
        ],
    )
    .expect("built");
    core_tri.cash_leg = core_tri
        .cash_leg
        .with_interest_dates(vec![d(2026, 8, 3)])
        .expect("interest date");
    assert_eq!(py_npv(&py_tri, &m), core_npv(&core_tri, &c));
    assert_eq!(py_par(&py_tri, &m), core_par(&core_tri, &c));
    let core_margin = core_tri.margin(&c).expect("margin");
    let py_margin = py_on(|py| crate::products::repo_margin(py, &py_tri, &m, None));
    assert_eq!(py_margin.exposure, core_margin.exposure);
    assert_eq!(py_margin.collateral_value, core_margin.collateral_value);
    assert_eq!(py_margin.required, core_margin.required);
    assert_eq!(py_margin.excess, core_margin.excess);
    assert_eq!(py_margin.haircut, core_margin.haircut);

    // A securities loan, against cash at a rebate and against securities,
    // its fee paid monthly.
    let monthly = vec![d(2026, 8, 3), d(2026, 9, 1)];
    for (side, rebate) in [("lend", Some(0.0175)), ("borrow", None)] {
        let py_loan = gil(|py| {
            let end = crate::to_python(py, end)
                .expect("convert test input")
                .into_bound(py);
            gc.securities_loan(
                start,
                &end,
                Named::parsed(side),
                &bond,
                99.25,
                5_000_000.0,
                0.0035,
                rebate,
                Some(1.0),
                None,
                Named::parsed("mtm"),
                Named::parsed("csa"),
                Some("UST-5Y"),
                None,
                None,
                Some(monthly.clone()),
            )
        })
        .expect("drafts");
        let terms = RepoTerms::from_template(
            &t,
            side.parse::<LoanSide>().expect("a side").repo_side(),
            start,
            end,
            RepoRate::Fixed(rebate.unwrap_or(0.0)),
            1.0,
        )
        .expect("terms");
        let lent = Repo::new(
            terms,
            bond.inner.clone(),
            helixrs::RepoAmount::Nominal(5_000_000.0),
            99.25,
        )
        .expect("built")
        .with_coupons(CouponTreatment::Classic)
        .with_interest_dates(monthly.clone())
        .expect("inside the term")
        .financed_on("UST-5Y");
        let core_loan = SecuritiesLoan::new(
            lent,
            0.0035,
            if rebate.is_some() {
                helixrs::LoanCollateral::Cash
            } else {
                helixrs::LoanCollateral::Securities
            },
        )
        .expect("a loan");
        assert_eq!(py_npv(&py_loan, &m), core_npv(&core_loan, &c), "{side}");
    }

    // A bond futures position over a two-bond basket: one row carried on its
    // own repo curve, the other falling back down the cascade.
    let delivery = d(2026, 12, 31);
    let future: PyBondFuture = bond_future(
        delivery,
        vec![
            PyBasketRow(bond.clone(), 0.8512, Some("UST-5Y".to_owned())),
            PyBasketRow(other.clone(), 0.8467, None),
        ],
        None,
    )
    .expect("well formed");
    let deliverables = vec![
        Deliverable {
            key: "UST-5Y".to_owned(),
            bond: bond.inner.clone(),
            conversion_factor: 0.8512,
            repo_group: None,
        },
        Deliverable {
            key: "1".to_owned(),
            bond: other.inner.clone(),
            conversion_factor: 0.8467,
            repo_group: None,
        },
    ];
    for short in [false, true] {
        let py_position = bond_future_position(
            &future,
            12.0,
            100_000.0,
            117.5,
            crate::vocab::Named::parsed(if short { "short" } else { "long" }),
        );
        let core_position = BondFuturePosition::from_deliverables(
            delivery,
            deliverables.clone(),
            12.0,
            100_000.0,
            117.5,
        );
        let core_position = if short {
            core_position.with_position(helixrs::Position::Short)
        } else {
            core_position
        };
        assert_eq!(
            py_npv(&py_position, &m),
            core_npv(&core_position, &c),
            "short={short}"
        );
    }
}
