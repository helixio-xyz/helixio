---
name: helixio-add-product
description: Add or extend a Helixio financial instrument across Rust pricing, risk, Python bindings and paired examples.
---

# Implement a product

Follow “Add a product” in CONTRIBUTING.md. Open the
[family map](references/families.md) first and pick the family whose contract
is closest: it lists that family's contract, pricing, binding, test and
example files. The steps below trace FxForward as one worked case. Adapt the
paths to the family you picked.

1. Write down contract dates, currencies, units, sign, settlement and invalid
   inputs. Start a known-value case from synthetic data. Check for an existing
   product or template that already represents these terms.
2. In crates/helixrs/src, define the validated contract in instruments/fx.rs,
   register its public variant in instruments.rs and check products.rs for
   constructors. Declare the input set with PricingRiskFactors. Keep one
   scalar-generic Priceable<R> calculation over PricingView in market/pricers/fx.rs.
3. Exercise missing inputs and boundary dates. Add expected risk axes to
   market/product_differential.rs, including zero exposures. Compare AAD
   against central differences with helixio-validate.
4. Bind the constructor in crates/helixio/src/products/fx.rs and register
   it in register_listed of crates/helixio/src/lib.rs. Export the name under crates/helixio/python/helixio and stub it in
   a new file under its _stubs folder, listed in _stubs/__init__.pyi. File
   round-trip rows and typed calls as new files too. Follow “Add to a shared
   list” in CONTRIBUTING.md for every list you add a name to.
   Follow helixio-dev to rebuild and run family tests, then the correspondence,
   stub, signature and parity checks in CONTRIBUTING.md.
5. Pair examples/python/fx/fx_forward.py with examples/rust/examples/fx/fx_forward.rs
   as a pattern. Match inputs, step numbers, output order and precision. Update
   examples/rust/Cargo.toml and examples/README.md with one line each. Write no
   count of examples. Run both examples. Add the changelog entry as a new file
   in changelog.d and leave CHANGELOG.md alone.
6. Update the contributor family map in this checkout. In the sibling
   helixio-ai repository, add a representative construction and its market
   template to skills/catalogue.py. Add the card to its family page under
   skills/helixio/references/products with an empty generated region, the
   FpML route, example and assumptions. Update the product index and any
   market templates in skills/helixio/references.
7. Update the Helixio AI skill's FpML reference for new reader elements.
   From helixio-ai run `python skills/catalogue.py`, `python skills/manage.py render`
   and the skill tests. Run the core checks here. Report numerical evidence
   and any remaining coverage gaps.
