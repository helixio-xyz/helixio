"""The name and five dimensions a book carries: set at construction or on a
copy, read back, kept by every book derived from it, saved with it, part of
what the book is, and read by no valuation."""

import copy
import pickle

import pytest

import helixio as hlx

from portfolio_desk import D1, D2, FIELDS, Desk, desk_market, portfolio, swaps, treasuries


def described(**extra):
    return hlx.Book(swaps() + treasuries(), reporting_currency="USD", **{field: field.upper() for field in FIELDS}, **extra)


def test_fields_set_at_construction_read_back():
    book = hlx.Book(swaps(), name="RATES-LDN", desk="RATES", trading_location="LDN")
    assert (book.label("name"), book.label("desk"), book.label("trading_location")) == ("RATES-LDN", "RATES", "LDN")
    assert [book.label(f) for f in ("portfolio", "business", "accounting_treatment")] == [None, None, None]


def test_a_book_with_no_metadata_reads_unset():
    assert [hlx.Book(swaps()).label(field) for field in FIELDS] == [None] * 6
    assert [hlx.Book().label(field) for field in FIELDS] == [None] * 6


def test_a_field_set_on_a_derived_copy_leaves_the_original():
    book = hlx.Book(swaps(), desk="RATES")
    moved = book.labelled(desk="GOVT", business="MACRO")
    assert (moved.label("desk"), moved.label("business")) == ("GOVT", "MACRO")
    assert (book.label("desk"), book.label("business")) == ("RATES", None)
    assert [t.id for t in moved.trades()] == [t.id for t in book.trades()]


def test_values_are_free_text_compared_exactly():
    assert hlx.Book(desk="Rates").label("desk") != hlx.Book(desk="RATES").label("desk")
    assert hlx.Book(desk=" Rates ").label("desk") == " Rates "
    assert hlx.Book(swaps(), desk="Rates") != hlx.Book(swaps(), desk="RATES")


def test_empty_text_clears_a_field():
    book = hlx.Book(swaps(), desk="RATES")
    assert book.labelled(desk="").label("desk") is None
    assert book.labelled(desk=None).label("desk") is None
    assert hlx.Book(desk="").label("desk") is None
    assert book.labelled().label("desk") == "RATES"


def test_a_field_name_outside_the_six_is_refused_listing_them():
    book = hlx.Book(swaps())
    for call in (lambda: book.label("dsek"), lambda: book.labelled(dsek="RATES")):
        with pytest.raises(ValueError) as refused:
            call()
        assert all(field in str(refused.value) for field in FIELDS)
    with pytest.raises(TypeError):
        hlx.Book(dsek="RATES")
    with pytest.raises(TypeError, match="desk"):
        book.labelled(desk=7)


def test_metadata_changes_no_number():
    # Each book on its own desk: two desks answer their first calls alike.
    bare = hlx.Book(swaps() + treasuries(), reporting_currency="USD", market=desk_market(Desk()).on(D1))
    book = described(market=desk_market(Desk()).on(D1))
    assert book.npv(as_of=D1) == bare.npv(as_of=D1)
    measures = ["npv", hlx.risk.rates.DV01, hlx.risk.rates.DV01_BUCKETED, hlx.risk.rates.DV01_BY_CURVE]
    assert book.report(measures, as_of=D1).to_dict() == bare.report(measures, as_of=D1).to_dict()
    assert book.npv_by_trade(as_of=D1).to_dict() == bare.npv_by_trade(as_of=D1).to_dict()
    assert book.risk(as_of=D1).npv() == bare.risk(as_of=D1).npv()
    assert book.carry_roll("3M").records().to_dict() == bare.carry_roll("3M").records().to_dict()
    for end in (D1, D2):
        explained, plain = book.explain_pnl(D1, end), bare.explain_pnl(D1, end)
        assert explained.records().to_dict() == plain.records().to_dict()
        assert explained.actual() == plain.actual() != 0.0


def test_books_derived_from_a_book_keep_its_metadata():
    held, _ = portfolio()
    book = described(market=held.market_context())
    derived = [
        book.through(hlx.Lens.currency("USD")),
        book.through(hlx.Lens.id_prefix("UST")),
        book.under(hlx.Scenario("+10bp").shift("rate", 0.001), as_of=D1),
        book.reporting_in("USD"),
        book.scaled(hlx.risk.Scales(rate="unit")),
        copy.copy(book),
        copy.deepcopy(book),
    ]
    assert len(derived[1]) == 1
    for other in derived:
        assert [other.label(field) for field in FIELDS] == [field.upper() for field in FIELDS]


def test_metadata_is_part_of_what_a_book_is():
    assert hlx.Book(swaps(), desk="RATES") != hlx.Book(swaps(), desk="GOVT")
    assert hlx.Book(swaps(), desk="RATES") != hlx.Book(swaps())
    assert hlx.Book(swaps(), desk="RATES") == hlx.Book(swaps(), desk="RATES")
    assert described() == described()
    assert hlx.Book(swaps()) != "a book"


def test_a_pickled_book_keeps_its_metadata():
    book = hlx.Book(swaps(), portfolio="MACRO", accounting_treatment="FVTPL")
    back = pickle.loads(pickle.dumps(book))
    assert back == book
    assert (back.label("portfolio"), back.label("accounting_treatment")) == ("MACRO", "FVTPL")
    assert back.label("desk") is None


def test_bytes_from_another_layout_are_refused_naming_the_writer():
    rebuild, (state, source) = hlx.Book(swaps(), desk="RATES").__reduce__()
    assert rebuild(state, source).label("desk") == "RATES"
    with pytest.raises(pickle.UnpicklingError):
        rebuild(state[:-9], source)
