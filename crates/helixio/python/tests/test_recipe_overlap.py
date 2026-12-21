"""A sheet whose recipe segments overlap: the binder keeps the earlier
segment's quotes, drops the later one's and reports them; a recipe states
`trim` (the default), `refuse` or `allow`."""

import datetime as dt

import pytest

import helixio as hlx

AS_OF = dt.date(2026, 11, 2)

# The examples' USD sheet with an overnight deposit: the December meeting's
# window runs 2026-12-10 to 2027-01-28, and DEC26 starts on 2026-12-16 inside it.
STRADDLING = {
    "USD-SOFR-DEPO": {"1D": 0.0395},
    "USD-SOFR-MeetingOIS": {"2026-12-09": 0.03816},
    "USD-SOFR-3M-FUT": {"DEC26": 96.105, "MAR27": 96.225, "JUN27": 96.310},
    "USD-SOFR-OIS": {"2Y": 0.03745, "3Y": 0.03731},
}


def _usd_book():
    swap = hlx.templates.get("USD-SOFR-OIS").swap(AS_OF).with_fixed_rate(0.04).build()
    return hlx.Book().add("T0", swap, 1.0)


def _with_overlap(overlap):
    """A market whose USD recipe is the shipped one stated with `overlap`."""
    segments = hlx.MarketContext(AS_OF).recipe("USD").discount_segments().to_dict()
    stated = hlx.curves.RecipeSpec(
        "USD",
        "USD",
        list(zip(segments["role"], segments["template"])),
        {"SOFR": "telescoping"},
        overlap=overlap,
    )

    class Source:
        def recipes(self, ask):
            return [stated]

    return hlx.MarketContext(AS_OF).with_recipes_from(_usd_book(), Source())


def test_a_recipe_trims_by_default_and_reports_what_it_dropped():
    market = hlx.MarketContext(AS_OF)
    assert market.recipe("USD").overlap().code() == "trim"
    marked = market.with_recipe_quotes("USD", STRADDLING)
    dropped = marked.dropped_quotes().to_dict()
    assert dropped["curve"] == ["discount(USD)"]
    assert dropped["template"] == ["USD-SOFR-3M-FUT"]
    assert dropped["locator"] == ["DEC26"]
    assert dropped["value"] == [96.105]
    assert "2026-12-09" in dropped["overlapped_by"][0]
    assert dropped["handover"] == [dt.date(2027, 1, 28)]
    kept = sum(len(v) for v in STRADDLING.values()) - 1
    assert marked.curve("discount(USD)").parameter_count() == kept
    assert len(market.recipe_calibration_instruments("USD", STRADDLING)) == kept


def test_a_clean_sheet_drops_nothing():
    clean = {"USD-SOFR-DEPO": {"1D": 0.0395}, "USD-SOFR-OIS": {"2Y": 0.0375, "5Y": 0.0377}}
    marked = hlx.MarketContext(AS_OF).with_recipe_quotes("USD", clean)
    assert len(marked.dropped_quotes()) == 0


def test_the_overlap_setting_is_part_of_the_recipe_as_data():
    for overlap in ("trim", "refuse", "allow"):
        spec = hlx.curves.RecipeSpec("USD", "USD", [("swaps", "USD-SOFR-OIS")], overlap=overlap)
        assert spec.overlap.code() == overlap
        recipe = spec.to_recipe()
        assert recipe.overlap().code() == overlap
        assert hlx.curves.RecipeSpec.of("USD", recipe).overlap.code() == overlap
    assert "overlap allow" in str(
        hlx.curves.RecipeSpec("USD", "USD", [("swaps", "USD-SOFR-OIS")], overlap="allow").to_recipe()
    )
    with pytest.raises(ValueError, match="trim, refuse, allow"):
        hlx.curves.RecipeSpec("USD", "USD", overlap="skip")


def test_refuse_raises_naming_both_quotes():
    market = _with_overlap("refuse")
    assert market.recipe("USD").overlap().code() == "refuse"
    with pytest.raises(ValueError, match="DEC26") as caught:
        market.with_recipe_quotes("USD", STRADDLING)
    assert "2027-01-28" in str(caught.value)


def test_allow_binds_every_quote():
    marked = _with_overlap("allow").with_recipe_quotes("USD", STRADDLING)
    assert len(marked.dropped_quotes()) == 0
    every = sum(len(v) for v in STRADDLING.values())
    assert marked.curve("discount(USD)").parameter_count() == every
