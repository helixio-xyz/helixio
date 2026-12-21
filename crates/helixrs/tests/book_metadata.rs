//! The name and five dimensions a book carries: set, read, kept by every
//! book derived from it, part of what the book is, and read by no valuation.

use crate::portfolio::{Desk, d1, portfolio, swaps, treasuries, usd};
use helixrs::{Book, Dimension, Lens, QuantityKind, Scale, Scales, Scenario, presets};

const SPELLINGS: [(Dimension, &str); 6] = [
    (Dimension::Name, "name"),
    (Dimension::Portfolio, "portfolio"),
    (Dimension::Desk, "desk"),
    (Dimension::Business, "business"),
    (Dimension::TradingLocation, "trading_location"),
    (Dimension::AccountingTreatment, "accounting_treatment"),
];

fn described() -> Book {
    SPELLINGS.iter().fold(
        Book::of([swaps(), treasuries()].concat()).reporting_in(usd()),
        |book, (dimension, spelling)| book.labelled(*dimension, spelling.to_uppercase()),
    )
}

#[test]
fn the_six_dimensions_parse_and_an_unknown_name_lists_them() {
    assert_eq!(Dimension::members().len(), 6);
    for (dimension, spelling) in SPELLINGS {
        assert_eq!(spelling.parse::<Dimension>().unwrap(), dimension);
        assert_eq!(dimension.code(), spelling);
        assert_eq!(dimension.to_string(), spelling);
    }
    let refused = "dsek".parse::<Dimension>().unwrap_err().to_string();
    for (_, spelling) in SPELLINGS {
        assert!(refused.contains(spelling), "{refused}");
    }
}

#[test]
fn a_dimension_is_set_read_back_and_cleared() {
    let bare = Book::of(swaps());
    assert!(
        Dimension::members()
            .iter()
            .all(|d| bare.label(*d).is_none())
    );
    let book = bare
        .clone()
        .labelled(Dimension::Name, "RATES-LDN")
        .labelled(Dimension::Desk, "RATES")
        .labelled(Dimension::TradingLocation, "LDN");
    assert_eq!(book.label(Dimension::Name), Some("RATES-LDN"));
    assert_eq!(book.label(Dimension::Desk), Some("RATES"));
    assert_eq!(book.label(Dimension::TradingLocation), Some("LDN"));
    for unset in [
        Dimension::Portfolio,
        Dimension::Business,
        Dimension::AccountingTreatment,
    ] {
        assert_eq!(book.label(unset), None);
    }
    let moved = book.clone().labelled(Dimension::Desk, "GOVT");
    assert_eq!(moved.label(Dimension::Desk), Some("GOVT"));
    assert_eq!(book.label(Dimension::Desk), Some("RATES"));
    assert_eq!(
        book.clone()
            .labelled(Dimension::Desk, "")
            .label(Dimension::Desk),
        None
    );
    // Free text, kept exactly.
    let spaced = bare.labelled(Dimension::Desk, " Rates ");
    assert_eq!(spaced.label(Dimension::Desk), Some(" Rates "));
    assert_ne!(spaced.label(Dimension::Desk), Some("RATES"));
}

#[test]
fn a_derived_book_keeps_the_metadata() {
    let desk = Desk::new();
    let market = portfolio(&desk).market_context().unwrap().clone();
    let book = described().attach_market(market);
    let same = |derived: &Book| {
        for (dimension, spelling) in SPELLINGS {
            assert_eq!(
                derived.label(dimension),
                Some(spelling.to_uppercase().as_str())
            );
        }
    };
    let view = book.through(&Lens::IdPrefix("UST".to_owned()));
    assert_eq!(view.len(), 1);
    same(&view);
    same(
        &book
            .under(&Scenario::parallel("+10bp", 0.001), d1())
            .unwrap(),
    );
    same(&book.clone().reporting_in(usd()));
    same(
        &book
            .clone()
            .scaled(Scales::new().with(QuantityKind::Rate, Scale::Unit)),
    );
    same(&book.clone());
}

#[test]
fn metadata_is_part_of_what_a_book_is() {
    let one = Book::of(swaps()).labelled(Dimension::Desk, "RATES");
    let other = Book::of(swaps()).labelled(Dimension::Desk, "GOVT");
    assert_ne!(one, other);
    assert_ne!(one, Book::of(swaps()));
    assert_ne!(one, Book::of(swaps()).labelled(Dimension::Desk, "Rates"));
    assert_eq!(one, Book::of(swaps()).labelled(Dimension::Desk, "RATES"));
    assert_eq!(described(), described());
}

#[test]
fn metadata_changes_no_number() {
    let desk = Desk::new();
    let market = portfolio(&desk).market_context().unwrap().clone();
    let bare = Book::of([swaps(), treasuries()].concat()).reporting_in(usd());
    let book = described();
    assert_eq!(
        book.npv_on(&market).unwrap().to_bits(),
        bare.npv_on(&market).unwrap().to_bits()
    );
    let (value, risk) = book.risk_on(&market).unwrap();
    let (bare_value, bare_risk) = bare.risk_on(&market).unwrap();
    assert_eq!(value.to_bits(), bare_value.to_bits());
    assert_eq!(risk.entries(), bare_risk.entries());
    let measures = [
        presets::NPV,
        presets::DV01,
        presets::DV01_BUCKETED,
        presets::DV01_BY_CURVE,
    ];
    assert_eq!(
        book.report_on(&market, &measures).unwrap(),
        bare.report_on(&market, &measures).unwrap()
    );
    assert_eq!(
        book.npv_by_trade_on(&market).unwrap(),
        bare.npv_by_trade_on(&market).unwrap()
    );
}

#[cfg(feature = "serde")]
#[test]
fn metadata_is_saved_with_the_book() {
    let book = described();
    let bytes = helixrs::persist::to_bytes(&book).expect("a book saves");
    let back: Book = helixrs::persist::from_bytes(&bytes).expect("and reads back");
    assert_eq!(back, book);
    assert_eq!(
        back.label(Dimension::AccountingTreatment),
        Some("ACCOUNTING_TREATMENT")
    );
    let bare: Book =
        helixrs::persist::from_bytes(&helixrs::persist::to_bytes(&Book::of(swaps())).unwrap())
            .unwrap();
    assert!(
        Dimension::members()
            .iter()
            .all(|d| bare.label(*d).is_none())
    );
}
