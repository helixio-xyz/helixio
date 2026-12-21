"""Verify the contributor family map against the core source tree."""

import re

import pytest

import helixio as hlx

import source_seam

FAMILIES = source_seam.contributor_skill_document("helixio-add-product", "references/families.md", 2_000)
ROOT = source_seam.README_PATH.parent
LABELS = (
    "Products", "Contract", "Pricing", "Risk tests", "Binding", "Parity tests",
    "Python tests", "Examples", "Templates", "FpML reader",
)


def registered_products():
    return {str(kind) for kind in hlx.products.ProductKind.members()}


def family_sections():
    """Family heading -> its text, leaving out the shared files section."""
    sections = dict(re.findall(r"^## (.+?)\n(.*?)(?=^## |\Z)", FAMILIES, re.S | re.M))
    sections.pop("Shared files")
    assert len(sections) >= 8, f"only {len(sections)} families found in the map"
    return sections


def test_every_location_the_family_map_names_exists():
    paths = {token for token in re.findall(r"`([^`]+)`", FAMILIES) if "/" in token}
    assert len(paths) > 100, f"only {len(paths)} locations read from the family map"
    stale = sorted(path for path in paths if not (ROOT / path).exists())
    assert not stale, f"the family map names locations that do not exist: {stale}"


def test_the_family_map_places_every_registered_product_once():
    placed = []
    for family, text in family_sections().items():
        line = re.search(r"^- \*\*Products:\*\* (.+)$", text, re.M)
        assert line, f"the {family} family lists no products"
        placed += re.findall(r"`(\w+)`", line.group(1))
    registered = registered_products()
    assert set(placed) == registered, (
        f"products in no family: {sorted(registered - set(placed))}; "
        f"listed and not registered: {sorted(set(placed) - registered)}"
    )
    assert len(placed) == len(set(placed)), "a product is listed in more than one family"


@pytest.mark.parametrize("family", sorted(family_sections()))
def test_every_family_carries_every_location_line(family):
    text = family_sections()[family]
    places = [text.find(f"- **{label}:**") for label in LABELS]
    missing = [label for label, place in zip(LABELS, places) if place < 0]
    assert not missing, f"the {family} family lacks {missing}"
    assert places == sorted(places), f"the {family} family lists its lines out of order"
