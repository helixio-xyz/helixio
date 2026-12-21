//! A book shares its instruments: booking, copying and putting a book under a
//! scenario hand a handle on, never a copy of an instrument's cashflows, and
//! no number moves because of it.

use crate::book_risk_pass::{market, single_tape, swap};
use crate::common::d;
use helixrs::{Book, Scenario, Trade};
use std::sync::Arc;

/// Whether every trade of `a` holds the very instrument the same trade of
/// `b` holds.
fn share_every_instrument(a: &Book, b: &Book) -> bool {
    a.len() == b.len()
        && a.trades()
            .iter()
            .zip(b.trades())
            .all(|(x, y)| Arc::ptr_eq(&x.instrument, &y.instrument))
}

fn shared_book(n: usize) -> Book {
    Book::of(
        (0..n)
            .map(|i| Trade::new(format!("swap-{i}"), swap(i, 9), 1.0))
            .collect(),
    )
}

/// Booking a handle keeps the handle: the trade refers to the instrument the
/// caller holds.
#[test]
fn booking_a_handle_does_not_copy_the_instrument() {
    let held = Arc::new(swap(4, 9));
    let book = Book::default().add("one", Arc::clone(&held), 1.0);
    assert!(Arc::ptr_eq(&held, &book.trades()[0].instrument));
}

/// A copy of a book holds the base book's instruments.
#[test]
fn a_cloned_book_shares_its_instruments() {
    let book = shared_book(64);
    assert!(share_every_instrument(&book, &book.clone()));
}

/// A book under a scenario holds the base book's instruments, and the base
/// book is as it was.
#[test]
fn a_book_under_a_scenario_shares_its_instruments() {
    let as_of = d(2026, 1, 1);
    let book = shared_book(64).attach_market(market());
    let before = book.clone();
    let shocked = book
        .under(&Scenario::new("nothing moved"), as_of)
        .expect("a scenario with no legs applies");
    assert!(share_every_instrument(&book, &shocked));
    assert_eq!(book, before);
}

/// One instrument in two books values the same from each.
#[test]
fn one_instrument_values_the_same_from_two_books() {
    let market = market();
    let held = Arc::new(swap(7, 9));
    let alone = Book::default()
        .add("alone", Arc::clone(&held), 1.0)
        .npv_on(&market)
        .expect("values");
    let long = Book::default().add("long", Arc::clone(&held), 3.0);
    let short = Book::default().add("short", Arc::clone(&held), -2.0);
    assert_eq!(long.npv_on(&market).expect("values"), alone * 3.0);
    assert_eq!(short.npv_on(&market).expect("values"), alone * -2.0);
}

/// Sharing moves no number: a book whose trades share a few instruments
/// values and risks, to the bit, as the book holding a copy per trade.
#[test]
fn a_sharing_book_values_and_risks_as_a_copying_one() {
    let market = market();
    let handles: Vec<_> = (0..9).map(|i| Arc::new(swap(i, 9))).collect();
    let sharing = Book::of(
        (0..900)
            .map(|i| Trade::new(format!("t-{i}"), Arc::clone(&handles[i % 9]), 1.0))
            .collect(),
    );
    let copying = Book::of(
        (0..900)
            .map(|i| Trade::new(format!("t-{i}"), swap(i % 9, 9), 1.0))
            .collect(),
    );
    assert_eq!(sharing, copying);
    let (shared_value, shared_risk) = single_tape(&sharing, &market);
    let (copied_value, copied_risk) = single_tape(&copying, &market);
    assert_eq!(shared_value.to_bits(), copied_value.to_bits());
    assert_eq!(shared_risk.entries(), copied_risk.entries());
}

/// A saved book reads back equal and values to the same number.
#[cfg(feature = "serde")]
#[test]
fn a_saved_book_reads_back_equal() {
    let market = market();
    let book = shared_book(40);
    let bytes = helixrs::persist::to_bytes(&book).expect("a book saves");
    let back: Book = helixrs::persist::from_bytes(&bytes).expect("and reads back");
    assert_eq!(back, book);
    assert_eq!(
        back.npv_on(&market).expect("values").to_bits(),
        book.npv_on(&market).expect("values").to_bits()
    );
}

/// One instrument booked as three trades is written once and read back as
/// one handle the three trades share; a fourth trade of an equal but separate
/// instrument stays separate.
#[cfg(feature = "serde")]
#[test]
fn a_shared_instrument_reads_back_shared() {
    let held = Arc::new(swap(5, 9));
    let book = Book::default()
        .add("a", Arc::clone(&held), 1.0)
        .add("b", Arc::clone(&held), 2.0)
        .add("c", Arc::clone(&held), -1.0)
        .add("d", swap(5, 9), 1.0);
    let once = helixrs::persist::to_bytes(&Book::default().add("a", Arc::clone(&held), 1.0))
        .expect("a book saves");
    let bytes = helixrs::persist::to_bytes(&book).expect("a book saves");
    assert!(
        bytes.len() < 3 * once.len(),
        "four trades on two instruments wrote {} bytes against {} for one",
        bytes.len(),
        once.len()
    );
    let back: Book = helixrs::persist::from_bytes(&bytes).expect("and reads back");
    assert_eq!(back, book);
    let trades = back.trades();
    assert!(Arc::ptr_eq(&trades[0].instrument, &trades[1].instrument));
    assert!(Arc::ptr_eq(&trades[0].instrument, &trades[2].instrument));
    assert!(!Arc::ptr_eq(&trades[0].instrument, &trades[3].instrument));
}

/// The quantity a DV01-sized add books is the target over one unit's DV01,
/// solved without touching the book, and it is the quantity the add books.
#[test]
fn a_sized_add_books_the_quantity_one_unit_solves() {
    let market = market();
    let held = Arc::new(swap(8, 9));
    let unit: f64 = Book::default()
        .add("unit", Arc::clone(&held), 1.0)
        .report_on(&market, &[helixrs::presets::DV01])
        .expect("risks")
        .iter()
        .map(|row| row.value)
        .sum();
    let book = shared_book(200).attach_market(market);
    let before = book.clone();
    let quantity = book.quantity_for_dv01(&held, 10_000.0).expect("sizes");
    assert_eq!(quantity.to_bits(), (10_000.0 / unit.abs()).to_bits());
    assert_eq!(book, before, "solving a quantity reads the book only");
    let sized = book
        .add_by_dv01("sized", Arc::clone(&held), 10_000.0)
        .expect("sizes");
    let booked = sized.trades().last().expect("the sized trade");
    assert_eq!(booked.quantity.to_bits(), quantity.to_bits());
    assert!(Arc::ptr_eq(&booked.instrument, &held));
}
