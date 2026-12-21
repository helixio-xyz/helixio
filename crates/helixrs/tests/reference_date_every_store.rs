//! A curve as of another date is refused at every store, not at one.
//!
//! A curve whose reference date is not the market's `as_of` is refused where it
//! is bound. Unrefused, a EUR swap priced against a projection curve six months
//! stale comes back at the opposite sign, with nothing to say so.
//!
//! Two halves hold it, in every profile. The checked form returns the
//! typed error at bind; each infallible binder records the mismatch, and the
//! market's view — the gate every valuation passes — refuses it with the same
//! error. And the set of stores that must check is read off `MarketContext`'s
//! own fields, so a store added without a check fails
//! [`every_dated_store_is_checked_where_it_is_written`] naming itself, rather
//! than reading exactly like a store that never needed one.

use crate::common::d;
use std::sync::Arc;

use helixrs::{
    CollateralSpec, Curve, CurveError, DayCountFraction, FlatHazard, FlatSpread, Inflation,
    LevelInterpolation, MarketContext, PiecewiseDiscount, PiecewiseInflation, Survival,
};
use jiff::civil::Date;

const AS_OF: (i32, u32, u32) = (2026, 1, 2);
const STALE: (i32, u32, u32) = (2025, 7, 1);

fn as_of() -> Date {
    d(AS_OF.0, AS_OF.1, AS_OF.2)
}

fn stale() -> Date {
    d(STALE.0, STALE.1, STALE.2)
}

fn curve(reference: Date) -> Arc<Curve> {
    Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(
            reference,
            &[(d(2027, 1, 4), 0.97), (d(2031, 1, 2), 0.88)],
        )
        .expect("a curve"),
    ))
}

fn spread(reference: Date) -> Arc<Curve> {
    Arc::new(Curve::FlatSpread(
        FlatSpread::new(reference, 0.005).expect("a spread"),
    ))
}

fn survival(reference: Date) -> Arc<Survival> {
    Arc::new(Survival::FlatHazard(
        FlatHazard::new(reference, 0.02, DayCountFraction::Act365Fixed).expect("a curve"),
    ))
}

fn inflation(reference: Date) -> Arc<Inflation> {
    Arc::new(Inflation::Piecewise(
        PiecewiseInflation::new(
            reference,
            &[(reference, 100.0), (d(2031, 1, 2), 112.0)],
            LevelInterpolation::Linear,
            DayCountFraction::Act365Fixed,
        )
        .expect("a curve"),
    ))
}

fn market() -> MarketContext {
    MarketContext::new(as_of())
}

// --- the checked form: every profile ------------------------------------------

#[test]
fn the_checked_projection_refuses_a_curve_as_of_another_date() {
    // A registered index, so the key check passes, and a projection curve six
    // months stale. Validating the key alone would hand the date to a form
    // whose assertion the release profile compiles out.
    let err = market()
        .with_projection_checked("EUR-EURIBOR-6M", curve(stale()))
        .expect_err("a projection curve as of another date is refused");
    let CurveError::ReferenceDateMismatch(mismatch) = &err else {
        panic!("a date refusal, not {err:?}");
    };
    assert_eq!(mismatch.key, "EUR-EURIBOR-6M");
    assert_eq!(mismatch.market, Some(as_of()));
    assert_eq!(mismatch.curve, stale());
    let message = err.to_string();
    for part in ["EUR-EURIBOR-6M", "2026-01-02", "2025-07-01"] {
        assert!(message.contains(part), "{message} names {part}");
    }
}

#[test]
fn the_checked_projection_still_refuses_an_unknown_index_first() {
    // Both checks, and the key is the one a caller reads first when both fail.
    let err = market()
        .with_projection_checked("EUR-NOTANINDEX-6M", curve(stale()))
        .expect_err("refused");
    assert!(matches!(err, CurveError::UnknownIndex(_)), "{err:?}");
}

#[test]
fn a_matching_curve_binds_through_the_checked_form_exactly_as_before() {
    let checked = market()
        .with_projection_checked("EUR-EURIBOR-6M", curve(as_of()))
        .expect("a matching curve binds");
    let plain = market().with_projection("EUR-EURIBOR-6M", curve(as_of()));
    assert_eq!(checked, plain);
}

// --- the infallible forms: refused at the view, in every profile -------------
//
// One per binder. The bind succeeds — the binders stay infallible — and the
// view refuses with the typed error naming the store's key and both dates.
// Nothing here depends on debug assertions being compiled in.

/// The view's refusal of `m`, as the mismatch it names.
fn refused(m: &MarketContext) -> helixrs::market::store::ReferenceDateMismatch {
    let lifted = m.lift::<f64>();
    match m.view(&lifted) {
        Err(helixrs::PricingError::Curve(CurveError::ReferenceDateMismatch(mismatch))) => *mismatch,
        Err(other) => panic!("a date refusal, not {other:?}"),
        Ok(_) => panic!("a misdated market viewed without complaint"),
    }
}

#[test]
fn every_infallible_binder_is_refused_at_the_view() {
    let eur = || CollateralSpec::Currency("EUR".parse().expect("ccy"));
    let cases: [(&str, MarketContext); 6] = [
        ("EUR", market().with_discount(eur(), curve(stale()))),
        (
            "EUR-EURIBOR-6M",
            market().with_projection("EUR-EURIBOR-6M", curve(stale())),
        ),
        (
            "BUND-5Y",
            market().with_repo_curve("BUND-5Y", curve(stale())),
        ),
        (
            "DE0000000002",
            market().with_security_spread("DE0000000002", spread(stale())),
        ),
        (
            "ACME",
            market().with_credit_curve(
                "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
                survival(stale()),
                Some(0.4),
            ),
        ),
        (
            "EUHICPXT",
            market().with_inflation_curve("EUHICPXT", inflation(stale())),
        ),
    ];
    for (key, m) in cases {
        let mismatch = refused(&m);
        assert!(mismatch.key.contains(key), "{key}: {mismatch:?}");
        assert_eq!(mismatch.market, Some(as_of()), "{key}");
        assert_eq!(mismatch.curve, stale(), "{key}");
    }
}

#[test]
fn binding_the_key_again_as_of_the_market_clears_the_refusal() {
    let stale_first = market()
        .with_projection("EUR-EURIBOR-6M", curve(stale()))
        .with_projection("EUR-EURIBOR-6M", curve(as_of()));
    let lifted = stale_first.lift::<f64>();
    assert!(
        stale_first.view(&lifted).is_ok(),
        "the re-bound key is clean"
    );
    assert_eq!(
        stale_first,
        market().with_projection("EUR-EURIBOR-6M", curve(as_of()))
    );
    // A clean bind under another key does not clear a misdated one.
    let still = market()
        .with_projection("EUR-EURIBOR-6M", curve(stale()))
        .with_projection("EUR-EURIBOR-3M", curve(as_of()));
    assert_eq!(refused(&still).key, "EUR-EURIBOR-6M");
}

// --- the guard: the set of checked stores, read off the struct ----------------

/// How a `MarketContext` field stands with respect to the invariant.
enum Standing {
    /// Holds curves that carry a reference date: every method that writes it
    /// must assert that date against `as_of` before it does.
    Dated,
    /// Recorded as not subject to the check, with the reason.
    Exempt(&'static str),
}

/// Every field of `MarketContext`, classified. A field in neither category —
/// one added to the struct and not placed here — fails the guard naming itself.
fn standing(field: &str) -> Option<Standing> {
    use Standing::{Dated, Exempt};
    Some(match field {
        "terms" => Dated,
        "observations" => {
            Exempt("spots and fixings; each fixing is dated by its own key, not a curve")
        }
        "marks" => Exempt(
            "model marks — correlations by detachment, pair or key, floors, degrees of \
             freedom, watched scalars — none of which carries a date",
        ),
        "vols" => Exempt(
            "vol surfaces, not curves: rate, credit and inflation grids are indexed in years \
             and carry no reference date; an FX surface carries one, but market-as-of names \
             curve stores, and whether a surface is held to as_of is its own decision",
        ),
        "bond_quotes" => Exempt(
            "observed bond quotes by identifier: a value and a measure, no curve; the spread \
             each derives is a dated curve bound through with_security_spread, which is checked",
        ),
        _ => return None,
    })
}

/// The field names of `MarketState`, in declaration order.
fn market_fields(source: &str) -> Vec<String> {
    let start = source
        .find("struct MarketState {")
        .expect("MarketState is declared in the store module");
    let body = &source[start..];
    let end = body.find("\n}\n").expect("the struct closes");
    body[..end]
        .lines()
        .skip(1)
        .map(str::trim)
        .map(|l| l.strip_prefix("pub(super) ").unwrap_or(l))
        .filter(|l| !l.starts_with("//") && !l.starts_with('#'))
        .filter_map(|l| l.split_once(':').map(|(name, _)| name.trim().to_owned()))
        .filter(|name| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
        .collect()
}

/// Every function in the store's source, by name, with its body stripped of
/// whitespace — rustfmt breaks `self.curves.insert(` across lines, and the
/// guard must not depend on how a line was wrapped.
///
/// Every function, not only the `with_*` binders: a guard that enumerated the
/// binder verbs would miss a store written by some other route, which is the
/// hole that left two stores with no assertion at all. Test-only code is
/// stripped first — the unit tests below the implementation write the same
/// fields and must not stand in for a binder.
fn functions(source: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in source.lines() {
        let trimmed = line.trim_start();
        let head = ["pub fn ", "pub(crate) fn ", "pub(super) fn ", "fn "]
            .iter()
            .find_map(|p| trimmed.strip_prefix(p));
        if let Some(head) = head {
            let name = head
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            out.push((name, String::new()));
        } else if let Some((_, body)) = out.last_mut() {
            body.extend(line.chars().filter(|c| !c.is_whitespace()));
        }
    }
    out
}

#[test]
fn every_market_field_is_classified() {
    let source = crate::common::market_store_source();
    let fields = market_fields(&source);
    assert!(
        fields.len() >= 4,
        "the field walk read too few fields to mean anything: {fields:?}"
    );
    let mut unplaced = Vec::new();
    for field in &fields {
        match standing(field) {
            Some(Standing::Dated) => {}
            Some(Standing::Exempt(reason)) => assert!(
                !reason.trim().is_empty(),
                "MarketContext field {field} is exempt without a reason"
            ),
            None => unplaced.push(field),
        }
    }
    assert!(
        unplaced.is_empty(),
        "MarketContext fields neither checked for a reference date nor recorded \
         as exempt with a reason: {unplaced:?}"
    );
    // An exemption is a decision, and a decision states its reason: one that
    // says nothing is an unchecked store wearing an exemption.
    for field in &fields {
        if let Some(Standing::Exempt(reason)) = standing(field) {
            assert!(
                reason.split_whitespace().count() >= 3,
                "{field} is exempt without a reason: {reason:?}"
            );
        }
    }
}

#[test]
fn every_dated_store_is_checked_where_it_is_written() {
    let source = crate::common::market_store_source();
    let fields = market_fields(&source);
    let functions = functions(&source);
    assert!(
        functions.len() >= 100,
        "the function walk read too few functions to mean anything ({})",
        functions.len()
    );
    let mut writers_seen = 0;
    let mut unchecked = Vec::new();
    for field in fields
        .iter()
        .filter(|f| matches!(standing(f), Some(Standing::Dated)))
    {
        let writes = [
            format!("self.state.{field}.insert("),
            format!("self.state.{field}.entry("),
            format!("self.state.{field}.extend("),
            format!("self.state.{field}="),
        ];
        for (name, body) in &functions {
            // An assignment, never a comparison: `self.curves==other.curves`
            // is how equality reads the store, not a write to it.
            let at = writes
                .iter()
                .flat_map(|w| body.match_indices(w.as_str()).map(move |(i, _)| (i, w)))
                .filter(|(i, w)| !w.ends_with('=') || !body[i + w.len()..].starts_with('='))
                .map(|(i, _)| i)
                .min();
            let Some(at) = at else {
                continue;
            };
            writers_seen += 1;
            match body.find("self.note_reference_date(") {
                Some(check) if check < at => {}
                _ => unchecked.push(format!("{name} writes {field}")),
            }
        }
    }
    assert!(
        writers_seen >= 6,
        "the six curve binders were not all found writing a dated store \
         ({writers_seen} seen) — the guard is reading the wrong thing"
    );
    assert!(
        unchecked.is_empty(),
        "functions that write a dated store without checking its reference date \
         first: {unchecked:?}"
    );
}
