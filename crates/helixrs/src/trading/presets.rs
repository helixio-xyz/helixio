//! The risk measures a desk names, declared once.
//!
//! A [`Measure`] is a point in a product space — an axis, a basis, an
//! aggregation, a scale — and most of that space is reachable but unnamed. A
//! [`Preset`] names the points a desk asks for by name (`DV01`, `PAR_LADDER`,
//! `CS01`), files each under the asset class its axis belongs to, and carries
//! the scale that name is conventionally quoted in.
//!
//! The table below is the vocabulary. The constants, [`Preset::ALL`] and the
//! accepted spellings a rejection lists are all generated from it, so none of
//! them can list a preset the others do not.

use crate::core::vocabulary::{VocabularyParseError, eq_normalized};
use crate::market::frame::{Aggregation, Basis, Column, Records, Scale};
use crate::market::risk::{AssetClass, RiskAxis};

use super::{BumpedKind, Measure};

/// A named risk measure: the point it names, and the scale it reports in when
/// asked for by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Preset {
    name: &'static str,
    measure: Measure,
    default_scale: Scale,
}

/// How a catalogued measure is computed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum How {
    /// A reduction of the one risk pass a report takes.
    RiskPass,
    /// A method of its own, named — a bumped revaluation or a model
    /// read-through a report refuses.
    Method(&'static str),
}

impl std::fmt::Display for How {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            How::RiskPass => f.write_str("report"),
            How::Method(method) => f.write_str(method),
        }
    }
}

impl Preset {
    /// The name a caller writes and a report row is keyed by.
    #[must_use]
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// The point in measure space it names, with no stated scale.
    #[must_use]
    pub fn measure(&self) -> Measure {
        self.measure
    }

    /// The scale it reports in when asked for by name and nothing else states
    /// one.
    #[must_use]
    pub fn default_scale(&self) -> Scale {
        self.default_scale
    }

    /// The asset class it is filed under — its axis's, so the two cannot
    /// disagree. `None` for [`NPV`], which belongs to every desk.
    #[must_use]
    pub fn asset_class(&self) -> Option<AssetClass> {
        self.measure.axis().map(RiskAxis::asset_class)
    }

    /// How it is computed.
    #[must_use]
    pub fn how(&self) -> How {
        match self.measure {
            Measure::Bumped(kind) => How::Method(kind.method()),
            Measure::Npv | Measure::Delta { .. } => How::RiskPass,
        }
    }

    /// What the market must hold beyond the curves the trades price on, in
    /// words — empty where it needs nothing more.
    #[must_use]
    pub fn requires(&self) -> &'static str {
        match self.measure {
            Measure::Npv => "",
            Measure::Delta {
                basis: Basis::Par, ..
            } => "a calibrated ladder",
            Measure::Delta { axis, .. } => match axis {
                RiskAxis::RateVol
                | RiskAxis::FxVol
                | RiskAxis::CreditVol
                | RiskAxis::InflationVol
                | RiskAxis::EquityVol => "a vol surface",
                RiskAxis::Correlation => "a base correlation",
                RiskAxis::Recovery => "a market recovery",
                RiskAxis::FuturePrice => "a quoted futures price",
                RiskAxis::Equity => "a quoted equity spot",
                RiskAxis::Rate
                | RiskAxis::Credit
                | RiskAxis::Fx
                | RiskAxis::Inflation
                | RiskAxis::SecuritySpread
                | RiskAxis::Repo => "",
            },
            Measure::Bumped(kind) => match kind {
                BumpedKind::Correlation => "a base correlation",
                BumpedKind::Recovery => "a market recovery",
                BumpedKind::QuoteHeldRecovery => {
                    "a calibrated survival curve and a market recovery"
                }
                BumpedKind::MarketVega => "a Hull-White fit",
            },
        }
    }

    /// This preset restated at `scale`: the same name, a stated scale.
    #[must_use]
    pub fn per(&self, scale: Scale) -> super::Request {
        super::Request {
            measure: self.measure.at(scale),
            preset_default: Some(self.default_scale),
        }
    }

    /// The presets filed under `class`, in table order.
    pub fn of_class(class: AssetClass) -> impl Iterator<Item = &'static Preset> {
        Preset::ALL
            .iter()
            .filter(move |p| p.asset_class() == Some(class))
    }
}

impl std::fmt::Display for Preset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name)
    }
}

/// A preset by name. Case and `_`/`-` are not significant, as for every other
/// named vocabulary; the rejection lists the table.
impl std::str::FromStr for Preset {
    type Err = VocabularyParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Preset::ALL
            .iter()
            .find(|p| eq_normalized(s, p.name))
            .copied()
            .ok_or_else(|| VocabularyParseError::new("risk measure preset", s, Preset::ACCEPTED))
    }
}

/// Presets as records: `name`, `class`, `measure`, `scale`, `how`,
/// `requires` — the catalogue a caller browses, and what [`Book::available_measures`]
/// answers with.
///
/// [`Book::available_measures`]: super::Book::available_measures
#[must_use]
pub fn catalogue_records(presets: &[&Preset]) -> Records {
    let text = |f: &dyn Fn(&Preset) -> String| Column::Text(presets.iter().map(|p| f(p)).collect());
    Records::new(vec![
        ("name", text(&|p| p.name().to_owned())),
        (
            "class",
            text(&|p| p.asset_class().map_or_default(|c| c.to_string())),
        ),
        ("measure", text(&|p| p.measure().to_string())),
        ("scale", text(&|p| p.default_scale().to_string())),
        ("how", text(&|p| p.how().to_string())),
        ("requires", text(&|p| p.requires().to_owned())),
    ])
}

const fn delta(axis: RiskAxis, basis: Basis, aggregation: Aggregation) -> Measure {
    Measure::Delta {
        axis,
        basis,
        aggregation,
        scale: None,
    }
}

/// Declares the table: one constant per preset, and from the same list
/// [`Preset::ALL`] and [`Preset::ACCEPTED`].
macro_rules! presets {
    ($( $(#[$doc:meta])* $konst:ident => $measure:expr, $scale:expr; )+) => {
        $(
            $(#[$doc])*
            pub const $konst: Preset = Preset {
                name: stringify!($konst),
                measure: $measure,
                default_scale: $scale,
            };
        )+

        impl Preset {
            /// Every preset, in catalogue order.
            pub const ALL: &'static [Preset] = &[$($konst),+];

            /// Every preset's name, in catalogue order — what a rejection lists.
            pub const ACCEPTED: &'static [&'static str] = &[$(stringify!($konst)),+];
        }
    };
}

use Aggregation::{Bucketed, ByCurve, Ladder, Total};
use Basis::{Par, Zero};
use RiskAxis::{
    Correlation, Credit, CreditVol, Equity, EquityVol, FuturePrice, Fx, FxVol, Inflation,
    InflationVol, Rate, RateVol, Recovery, Repo, SecuritySpread,
};

presets! {
    /// Present value.
    NPV => Measure::Npv, Scale::Unit;

    // --- Rates ---
    /// Rate delta at the curve-node basis, one number, per basis point.
    DV01 => delta(Rate, Zero, Total), Scale::Bp;
    /// Rate delta by tenor bucket.
    DV01_BUCKETED => delta(Rate, Zero, Bucketed), Scale::Bp;
    /// Rate delta by curve — discount separable from projection.
    DV01_BY_CURVE => delta(Rate, Zero, ByCurve), Scale::Bp;
    /// Rate delta per curve pillar.
    DV01_LADDER => delta(Rate, Zero, Ladder), Scale::Bp;
    /// Rate delta against the calibrating instruments' quotes, one number.
    PAR_DV01 => delta(Rate, Par, Total), Scale::Bp;
    /// Rate delta per calibrating instrument — the ladder a desk hedges from.
    PAR_LADDER => delta(Rate, Par, Ladder), Scale::Bp;
    /// Repo-curve delta.
    REPO01 => delta(Repo, Zero, Total), Scale::Bp;
    /// Rate vega, one number, per basis point of (normal) vol.
    VEGA => delta(RateVol, Zero, Total), Scale::Bp;
    /// Rate vega per vol node.
    VEGA_LADDER => delta(RateVol, Zero, Ladder), Scale::Bp;
    /// Rate vega against the grid quotes a SABR surface was fitted to, one
    /// number.
    VEGA_PAR => delta(RateVol, Par, Total), Scale::Bp;
    /// Rate vega per grid quote a SABR surface was fitted to.
    VEGA_PAR_LADDER => delta(RateVol, Par, Ladder), Scale::Bp;
    /// Vega per quoted swaption through a Hull-White fit.
    MARKET_VEGA => Measure::Bumped(BumpedKind::MarketVega), Scale::Unit;
    /// Futures delta per quoted listed future, per price point — the
    /// underlying exposure of an option on a bond future.
    FUTURE_DELTA => delta(FuturePrice, Zero, Ladder), Scale::Unit;

    // --- Credit ---
    /// Credit delta at the hazard basis, one number.
    CS01 => delta(Credit, Zero, Total), Scale::Bp;
    /// Credit delta by tenor bucket.
    CS01_BUCKETED => delta(Credit, Zero, Bucketed), Scale::Bp;
    /// Credit delta by entity curve.
    CS01_BY_CURVE => delta(Credit, Zero, ByCurve), Scale::Bp;
    /// Credit delta per calibrating CDS.
    PAR_CS01_LADDER => delta(Credit, Par, Ladder), Scale::Bp;
    /// A bond's delta to its own spread over its benchmark.
    SPREAD01 => delta(SecuritySpread, Zero, Total), Scale::Bp;
    /// Recovery delta per entity, per recovery point, the survival curve held.
    RECOVERY01 => delta(Recovery, Zero, Ladder), Scale::Percent;
    /// Recovery sensitivity by central difference, the survival curve held.
    RECOVERY_BUMPED => Measure::Bumped(BumpedKind::Recovery), Scale::Unit;
    /// Recovery sensitivity by central difference, the CDS quotes held.
    RECOVERY_QUOTE_HELD => Measure::Bumped(BumpedKind::QuoteHeldRecovery), Scale::Unit;
    /// Base-correlation delta per point, per correlation point.
    CORRELATION => delta(Correlation, Zero, Ladder), Scale::Percent;
    /// Base-correlation sensitivity by central difference per skew.
    CORRELATION_BUMPED => Measure::Bumped(BumpedKind::Correlation), Scale::Unit;
    /// CDS option vega, one number, per vol point.
    CREDIT_VEGA => delta(CreditVol, Zero, Total), Scale::VolPoint;
    /// CDS option vega per credit vol node.
    CREDIT_VEGA_LADDER => delta(CreditVol, Zero, Ladder), Scale::VolPoint;

    // --- FX ---
    /// FX delta per spot, per unit of spot. Not per percent: the derivative is
    /// against the spot's absolute level.
    FX_DELTA => delta(Fx, Zero, Ladder), Scale::Unit;
    /// FX vega, one number, per vol point.
    FX_VEGA => delta(FxVol, Zero, Total), Scale::VolPoint;
    /// FX vega per vol node.
    FX_VEGA_LADDER => delta(FxVol, Zero, Ladder), Scale::VolPoint;

    // --- Inflation ---
    /// Inflation delta against the calibrating swaps' breakevens, one number.
    /// Par, because at the node basis the inputs are undated index levels.
    INF01 => delta(Inflation, Par, Total), Scale::Bp;
    /// Inflation delta by tenor bucket of the calibrating swaps.
    INF01_BUCKETED => delta(Inflation, Par, Bucketed), Scale::Bp;
    /// Inflation delta per calibrating swap.
    INF01_LADDER => delta(Inflation, Par, Ladder), Scale::Bp;
    /// Inflation vega, one number, per basis point of vol — the rate vega's
    /// scale, and a YoY surface's normal convention.
    INFLATION_VEGA => delta(InflationVol, Zero, Total), Scale::Bp;
    /// Inflation vega per vol node.
    INFLATION_VEGA_LADDER => delta(InflationVol, Zero, Ladder), Scale::Bp;

    // --- Equity ---
    /// Equity delta per quoted spot, per unit of price.
    EQUITY_DELTA => delta(Equity, Zero, Ladder), Scale::Unit;
    /// Equity vega, summed over the vol nodes, per vol point.
    EQUITY_VEGA => delta(EquityVol, Zero, Total), Scale::VolPoint;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::vocabulary::normalize;
    use std::collections::BTreeSet;

    /// No two presets name one point, and no two names collide once case and
    /// separators are folded — either would make a name mean two things.
    #[test]
    fn names_and_points_are_unique() {
        let mut points = Vec::new();
        let mut names = BTreeSet::new();
        for p in Preset::ALL {
            assert!(
                !points.contains(&p.measure()),
                "{} names a point already named",
                p.name()
            );
            points.push(p.measure());
            assert!(names.insert(normalize(p.name())), "{} collides", p.name());
            assert_eq!(p.measure().scale(), None, "{} states a scale", p.name());
        }
        assert_eq!(Preset::ACCEPTED.len(), Preset::ALL.len());
    }

    /// Every class has a preset, and every preset but NPV has a class.
    #[test]
    fn every_class_is_populated() {
        for class in AssetClass::ALL {
            assert!(Preset::of_class(class).next().is_some(), "{class}");
        }
        for p in Preset::ALL {
            assert_eq!(p.asset_class().is_none(), p.name() == "NPV", "{}", p.name());
        }
    }

    /// The readings a desk means by the names.
    #[test]
    fn the_names_mean_what_a_desk_means() {
        assert_eq!(PAR_LADDER.measure(), delta(Rate, Par, Ladder));
        assert_eq!(PAR_LADDER.default_scale(), Scale::Bp);
        assert_eq!(DV01.measure(), delta(Rate, Zero, Total));
        assert_eq!(DV01.default_scale(), Scale::Bp);
        assert_eq!(
            RECOVERY_QUOTE_HELD.how(),
            How::Method("credit_bumps(\"recovery-quote-held\")")
        );
        assert_eq!(RECOVERY01.how(), How::RiskPass);
        assert_eq!(PAR_DV01.requires(), "a calibrated ladder");
    }

    /// A name parses under any case and separator, and an unknown one lists
    /// the table.
    #[test]
    fn names_parse_and_a_rejection_lists_the_table() {
        for p in Preset::ALL {
            assert_eq!(&p.name().parse::<Preset>().unwrap(), p);
            assert_eq!(&p.name().to_ascii_lowercase().parse::<Preset>().unwrap(), p);
        }
        let err = "PV01".parse::<Preset>().unwrap_err();
        assert_eq!(err.accepted(), Preset::ACCEPTED);
        assert!(err.to_string().contains("PAR_LADDER"), "{err}");
    }
}
