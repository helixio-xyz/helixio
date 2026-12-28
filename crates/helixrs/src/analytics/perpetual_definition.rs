//! Dated definitions of perpetual contracts, as a venue stated them.
//!
//! A [`PerpetualDefinition`] holds what one venue said about one instrument in
//! one risk universe from one time. [`PerpetualDefinitions`] holds every
//! version and finds the one in force at a time. The caller supplies them:
//! nothing here names a venue or holds its settings.
//!
//! # What is refused
//!
//! A definition is never guessed. A time before the first version, or after
//! one that ended, has no definition. A term the sources disagree on is listed
//! as unresolved with the readings kept as [`TermEvidence`], and reading it is
//! refused. So is reading a term that was left out. A later or current value is
//! never used in its place.

use std::collections::BTreeMap;
use std::fmt;

use jiff::Timestamp;

use crate::analytics::funding::{FundingError, FundingPolicy};
use crate::instruments::perpetual::{
    InversePerpetual, InversePerpetualTerms, LinearPerpetual, LinearPerpetualTerms,
    PerpetualContract, PerpetualError, QuantoPerpetual, QuantoPerpetualTerms,
};

/// What one source said a term was, and when it was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TermEvidence {
    /// The term's name, as a field of [`PerpetualDefinitionTerms`].
    pub term: String,
    /// The value as the source wrote it, with its units.
    pub value: String,
    /// Where it was read, such as a page's address.
    pub source: String,
    /// When it was read.
    pub read_at: Timestamp,
}

/// The terms of a [`PerpetualDefinition`]. A term left as `None` is not
/// stated, and reading it is refused.
#[derive(Clone, Debug, PartialEq)]
pub struct PerpetualDefinitionTerms {
    /// The venue.
    pub venue: String,
    /// The venue's risk universe, as it identifies it.
    pub risk_universe: String,
    /// The venue's name for the instrument.
    pub instrument: String,
    /// When the definition takes effect.
    pub effective_from: Timestamp,
    /// When it stops, excluded, if it did so without a later version.
    pub effective_to: Option<Timestamp>,
    /// What the contract is on.
    pub underlying: String,
    /// The asset prices are quoted in.
    pub quote: String,
    /// The asset P&L, funding and fees are paid in. It decides the kind of
    /// contract: linear in the quote asset, inverse in the underlying, and
    /// otherwise a quanto.
    pub settlement: Option<String>,
    /// Units of the underlying per contract, or of the quote asset for an
    /// inverse one.
    pub multiplier: Option<f64>,
    /// Units of the settlement asset per unit of the quote asset, for a quanto.
    /// No other contract reads it.
    pub conversion_rate: Option<f64>,
    /// The smallest step in size, in contracts. Zero where there is none.
    pub quantity_increment: Option<f64>,
    /// Where the index price comes from.
    pub index_source: Option<String>,
    /// Where the mark price comes from.
    pub mark_source: Option<String>,
    /// The assets accepted as collateral.
    pub collateral: Option<Vec<String>>,
    /// The hours it trades, such as `24/7`. It is kept and not interpreted.
    pub trading_calendar: Option<String>,
    /// Hours between funding payments. Zero where funding accrues continuously.
    pub funding_interval_hours: Option<f64>,
    /// The hours over which a premium is paid away.
    pub convergence_hours: Option<f64>,
    /// The interest part of the funding rate, per hour.
    pub interest_rate: Option<f64>,
    /// The furthest the interest part may move the rate, per hour.
    pub interest_bound: Option<f64>,
    /// The lowest funding rate, per hour. Negative infinity where there is none.
    pub min_rate: Option<f64>,
    /// The highest funding rate, per hour. Infinity where there is none.
    pub max_rate: Option<f64>,
    /// The terms whose value is not settled, by field name.
    pub unresolved: Vec<String>,
    /// What each source said.
    pub evidence: Vec<TermEvidence>,
}

impl PerpetualDefinitionTerms {
    /// Terms with only their key, underlying and quote stated, to fill in with
    /// `..PerpetualDefinitionTerms::new(…)`.
    #[must_use]
    pub fn new(
        venue: impl Into<String>,
        risk_universe: impl Into<String>,
        instrument: impl Into<String>,
        effective_from: Timestamp,
        underlying: impl Into<String>,
        quote: impl Into<String>,
    ) -> Self {
        Self {
            venue: venue.into(),
            risk_universe: risk_universe.into(),
            instrument: instrument.into(),
            effective_from,
            effective_to: None,
            underlying: underlying.into(),
            quote: quote.into(),
            settlement: None,
            multiplier: None,
            conversion_rate: None,
            quantity_increment: None,
            index_source: None,
            mark_source: None,
            collateral: None,
            trading_calendar: None,
            funding_interval_hours: None,
            convergence_hours: None,
            interest_rate: None,
            interest_bound: None,
            min_rate: None,
            max_rate: None,
            unresolved: Vec::new(),
            evidence: Vec::new(),
        }
    }

    /// The terms that may be left out or unresolved, and whether each is
    /// stated.
    fn stated(&self) -> [(&'static str, bool); 14] {
        [
            ("settlement", self.settlement.is_some()),
            ("multiplier", self.multiplier.is_some()),
            ("conversion_rate", self.conversion_rate.is_some()),
            ("quantity_increment", self.quantity_increment.is_some()),
            ("index_source", self.index_source.is_some()),
            ("mark_source", self.mark_source.is_some()),
            ("collateral", self.collateral.is_some()),
            ("trading_calendar", self.trading_calendar.is_some()),
            (
                "funding_interval_hours",
                self.funding_interval_hours.is_some(),
            ),
            ("convergence_hours", self.convergence_hours.is_some()),
            ("interest_rate", self.interest_rate.is_some()),
            ("interest_bound", self.interest_bound.is_some()),
            ("min_rate", self.min_rate.is_some()),
            ("max_rate", self.max_rate.is_some()),
        ]
    }
}

/// One version of a perpetual contract's definition.
#[derive(Clone, Debug, PartialEq)]
pub struct PerpetualDefinition {
    terms: PerpetualDefinitionTerms,
}

/// Every version of a set of perpetual definitions.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PerpetualDefinitions {
    versions: BTreeMap<(String, String, String), BTreeMap<Timestamp, PerpetualDefinition>>,
}

/// A definition that was refused, or that does not answer what was asked.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum DefinitionError {
    /// A name or source is blank.
    Blank {
        /// The term left blank.
        term: &'static str,
    },
    /// A number outside what the term may be.
    InvalidNumber {
        /// The term refused.
        term: &'static str,
        /// The value given.
        value: f64,
    },
    /// An unresolved term or a piece of evidence names no term.
    UnknownTerm {
        /// The name given.
        term: String,
    },
    /// A term is given a value and listed as unresolved.
    StatedAndUnresolved {
        /// The term.
        term: String,
    },
    /// The definition ends no later than it starts.
    EndsBeforeStart {
        /// When it takes effect.
        effective_from: Timestamp,
        /// When it stops.
        effective_to: Timestamp,
    },
    /// Two versions of one definition take effect at one time.
    DuplicateVersion {
        /// The instrument.
        instrument: String,
        /// The time repeated.
        effective_from: Timestamp,
    },
    /// No version is in force at the time asked for.
    NotInForce {
        /// The venue asked for.
        venue: String,
        /// The risk universe asked for.
        risk_universe: String,
        /// The instrument asked for.
        instrument: String,
        /// The time asked for.
        at: Timestamp,
    },
    /// The sources do not settle the term.
    Unresolved {
        /// The instrument.
        instrument: String,
        /// The term.
        term: &'static str,
        /// What each source said.
        readings: Vec<TermEvidence>,
    },
    /// The definition leaves the term out.
    NotStated {
        /// The instrument.
        instrument: String,
        /// The term.
        term: &'static str,
    },
    /// The terms do not make a contract.
    Contract(PerpetualError),
    /// The terms do not make a funding policy.
    Funding(FundingError),
}

impl fmt::Display for DefinitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Blank { term } => write!(f, "a definition's {term} must not be blank"),
            Self::InvalidNumber { term, value } => {
                write!(f, "a definition's {term} is not valid, got {value}")
            }
            Self::UnknownTerm { term } => write!(f, "{term} is not a term of a definition"),
            Self::StatedAndUnresolved { term } => {
                write!(f, "{term} is given a value and listed as unresolved")
            }
            Self::EndsBeforeStart {
                effective_from,
                effective_to,
            } => write!(
                f,
                "a definition must end after it takes effect, got {effective_from} to \
                 {effective_to}"
            ),
            Self::DuplicateVersion {
                instrument,
                effective_from,
            } => write!(
                f,
                "two definitions of {instrument} take effect at {effective_from}"
            ),
            Self::NotInForce {
                venue,
                risk_universe,
                instrument,
                at,
            } => write!(
                f,
                "no definition of {instrument} on {venue}, risk universe {risk_universe}, is in \
                 force at {at}"
            ),
            Self::Unresolved {
                instrument,
                term,
                readings,
            } => {
                write!(f, "{instrument}: {term} is unresolved")?;
                for (i, r) in readings.iter().enumerate() {
                    let lead = if i == 0 { ": " } else { "; " };
                    write!(f, "{lead}{} from {}, read {}", r.value, r.source, r.read_at)?;
                }
                Ok(())
            }
            Self::NotStated { instrument, term } => {
                write!(f, "{instrument}: the definition does not state {term}")
            }
            Self::Contract(cause) => write!(f, "{cause}"),
            Self::Funding(cause) => write!(f, "{cause}"),
        }
    }
}

impl std::error::Error for DefinitionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Contract(cause) => Some(cause),
            Self::Funding(cause) => Some(cause),
            _ => None,
        }
    }
}

impl PerpetualDefinition {
    /// The definition described by `terms`.
    ///
    /// # Errors
    ///
    /// [`DefinitionError`] for a blank name, a number outside what its term may
    /// be, dates that run backwards, or an unresolved term that is unknown or
    /// has a value.
    pub fn new(terms: PerpetualDefinitionTerms) -> Result<Self, DefinitionError> {
        let blank = |text: &str| text.trim().is_empty();
        for (term, text) in [
            ("venue", Some(&terms.venue)),
            ("risk_universe", Some(&terms.risk_universe)),
            ("instrument", Some(&terms.instrument)),
            ("underlying", Some(&terms.underlying)),
            ("quote", Some(&terms.quote)),
            ("settlement", terms.settlement.as_ref()),
            ("index_source", terms.index_source.as_ref()),
            ("mark_source", terms.mark_source.as_ref()),
            ("trading_calendar", terms.trading_calendar.as_ref()),
        ] {
            if text.is_some_and(|text| blank(text)) {
                return Err(DefinitionError::Blank { term });
            }
        }
        if terms.collateral.iter().flatten().any(|asset| blank(asset)) {
            return Err(DefinitionError::Blank { term: "collateral" });
        }
        let positive = |v: f64| v.is_finite() && v > 0.0;
        let not_negative = |v: f64| v.is_finite() && v >= 0.0;
        for (term, value, valid) in [
            (
                "multiplier",
                terms.multiplier,
                &positive as &dyn Fn(f64) -> bool,
            ),
            (
                "quantity_increment",
                terms.quantity_increment,
                &not_negative,
            ),
            (
                "funding_interval_hours",
                terms.funding_interval_hours,
                &not_negative,
            ),
            ("conversion_rate", terms.conversion_rate, &positive),
            ("convergence_hours", terms.convergence_hours, &positive),
            ("interest_rate", terms.interest_rate, &f64::is_finite),
            ("interest_bound", terms.interest_bound, &not_negative),
            ("min_rate", terms.min_rate, &|v| v < f64::INFINITY),
            ("max_rate", terms.max_rate, &|v| v > f64::NEG_INFINITY),
        ] {
            if let Some(value) = value
                && !valid(value)
            {
                return Err(DefinitionError::InvalidNumber { term, value });
            }
        }
        if let Some(effective_to) = terms.effective_to
            && effective_to <= terms.effective_from
        {
            return Err(DefinitionError::EndsBeforeStart {
                effective_from: terms.effective_from,
                effective_to,
            });
        }
        let stated = terms.stated();
        let find = |name: &str| {
            stated
                .iter()
                .find(|(term, _)| *term == name)
                .ok_or_else(|| DefinitionError::UnknownTerm {
                    term: name.to_owned(),
                })
        };
        for term in &terms.unresolved {
            if find(term)?.1 {
                return Err(DefinitionError::StatedAndUnresolved { term: term.clone() });
            }
        }
        for reading in &terms.evidence {
            find(&reading.term)?;
            for (term, text) in [
                ("evidence value", &reading.value),
                ("source", &reading.source),
            ] {
                if blank(text) {
                    return Err(DefinitionError::Blank { term });
                }
            }
        }
        Ok(Self { terms })
    }

    /// Every term as given. The methods below refuse one that is unresolved or
    /// left out.
    #[must_use]
    pub fn terms(&self) -> &PerpetualDefinitionTerms {
        &self.terms
    }

    fn read<T: Clone>(&self, term: &'static str, value: Option<&T>) -> Result<T, DefinitionError> {
        if let Some(value) = value {
            return Ok(value.clone());
        }
        let instrument = self.terms.instrument.clone();
        if self.terms.unresolved.iter().any(|t| t == term) {
            let of_term = |r: &&TermEvidence| r.term == term;
            return Err(DefinitionError::Unresolved {
                instrument,
                term,
                readings: self
                    .terms
                    .evidence
                    .iter()
                    .filter(of_term)
                    .cloned()
                    .collect(),
            });
        }
        Err(DefinitionError::NotStated { instrument, term })
    }

    /// The contract, ready for a position.
    ///
    /// # Errors
    ///
    /// [`DefinitionError`] where the settlement asset, multiplier, quantity
    /// increment or a quanto's conversion rate is unresolved or left out.
    pub fn contract(&self) -> Result<PerpetualContract, DefinitionError> {
        let t = &self.terms;
        let settlement = self.read("settlement", t.settlement.as_ref())?;
        let multiplier = self.read("multiplier", t.multiplier.as_ref())?;
        let increment = self.read("quantity_increment", t.quantity_increment.as_ref())?;
        let quantity_increment = (increment != 0.0).then_some(increment);
        let (underlying, quote) = (t.underlying.clone(), t.quote.clone());
        let contract = if settlement == quote {
            LinearPerpetual::new(LinearPerpetualTerms {
                underlying,
                quote,
                settlement,
                multiplier,
                quantity_increment,
            })
            .map(PerpetualContract::from)
        } else if settlement == underlying {
            InversePerpetual::new(InversePerpetualTerms {
                underlying,
                quote,
                multiplier,
                quantity_increment,
            })
            .map(PerpetualContract::from)
        } else {
            QuantoPerpetual::new(QuantoPerpetualTerms {
                underlying,
                quote,
                settlement,
                multiplier,
                conversion_rate: self.read("conversion_rate", t.conversion_rate.as_ref())?,
                quantity_increment,
            })
            .map(PerpetualContract::from)
        };
        contract.map_err(DefinitionError::Contract)
    }

    /// The rule that turns a premium into a funding rate.
    ///
    /// # Errors
    ///
    /// [`DefinitionError`] where any part of the rule is unresolved or left
    /// out, or the caps cross.
    pub fn funding_policy(&self) -> Result<FundingPolicy, DefinitionError> {
        let t = &self.terms;
        let cap = |rate: f64| rate.is_finite().then_some(rate);
        let policy = FundingPolicy {
            convergence_hours: self.read("convergence_hours", t.convergence_hours.as_ref())?,
            interest_rate: self.read("interest_rate", t.interest_rate.as_ref())?,
            interest_bound: self.read("interest_bound", t.interest_bound.as_ref())?,
            min_rate: cap(self.read("min_rate", t.min_rate.as_ref())?),
            max_rate: cap(self.read("max_rate", t.max_rate.as_ref())?),
        };
        policy.hourly_rate(0.0).map_err(DefinitionError::Funding)?;
        Ok(policy)
    }

    /// Hours between funding payments, zero where funding accrues continuously.
    ///
    /// # Errors
    ///
    /// [`DefinitionError`] where it is unresolved or left out.
    pub fn funding_interval_hours(&self) -> Result<f64, DefinitionError> {
        self.read(
            "funding_interval_hours",
            self.terms.funding_interval_hours.as_ref(),
        )
    }

    /// Where the index price comes from.
    ///
    /// # Errors
    ///
    /// [`DefinitionError`] where it is unresolved or left out.
    pub fn index_source(&self) -> Result<String, DefinitionError> {
        self.read("index_source", self.terms.index_source.as_ref())
    }

    /// Where the mark price comes from.
    ///
    /// # Errors
    ///
    /// [`DefinitionError`] where it is unresolved or left out.
    pub fn mark_source(&self) -> Result<String, DefinitionError> {
        self.read("mark_source", self.terms.mark_source.as_ref())
    }

    /// The assets accepted as collateral.
    ///
    /// # Errors
    ///
    /// [`DefinitionError`] where they are unresolved or left out.
    pub fn collateral(&self) -> Result<Vec<String>, DefinitionError> {
        self.read("collateral", self.terms.collateral.as_ref())
    }

    /// The hours it trades, as the caller wrote them.
    ///
    /// # Errors
    ///
    /// [`DefinitionError`] where they are unresolved or left out.
    pub fn trading_calendar(&self) -> Result<String, DefinitionError> {
        self.read("trading_calendar", self.terms.trading_calendar.as_ref())
    }
}

impl PerpetualDefinitions {
    /// Every version given, in any order.
    ///
    /// # Errors
    ///
    /// [`DefinitionError::DuplicateVersion`] where two versions of one
    /// definition take effect together.
    pub fn new(
        definitions: impl IntoIterator<Item = PerpetualDefinition>,
    ) -> Result<Self, DefinitionError> {
        let mut book = Self::default();
        for definition in definitions {
            let t = &definition.terms;
            let key = (
                t.venue.clone(),
                t.risk_universe.clone(),
                t.instrument.clone(),
            );
            let effective_from = t.effective_from;
            let versions = book.versions.entry(key).or_default();
            if versions.contains_key(&effective_from) {
                return Err(DefinitionError::DuplicateVersion {
                    instrument: definition.terms.instrument,
                    effective_from,
                });
            }
            versions.insert(effective_from, definition);
        }
        Ok(book)
    }

    /// The version in force at `at`: the latest to have taken effect, unless it
    /// has ended. A version that ended does not bring an earlier one back.
    ///
    /// # Errors
    ///
    /// [`DefinitionError::NotInForce`] where there is none.
    pub fn in_force(
        &self,
        venue: &str,
        risk_universe: &str,
        instrument: &str,
        at: Timestamp,
    ) -> Result<&PerpetualDefinition, DefinitionError> {
        let key = (
            venue.to_owned(),
            risk_universe.to_owned(),
            instrument.to_owned(),
        );
        self.versions
            .get(&key)
            .and_then(|versions| versions.range(..=at).next_back())
            .map(|(_, definition)| definition)
            .filter(|definition| definition.terms.effective_to.is_none_or(|end| at < end))
            .ok_or_else(|| {
                let (venue, risk_universe, instrument) = key.clone();
                DefinitionError::NotInForce {
                    venue,
                    risk_universe,
                    instrument,
                    at,
                }
            })
    }
}
