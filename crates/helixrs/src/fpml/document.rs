//! The document layer: namespace check, element access by local name, and
//! the one error type every refusal is spelled in.

use std::fmt;

use jiff::civil::Date;
use roxmltree::{Document, Node};

/// The namespace every document the reader accepts declares.
pub const NAMESPACE: &str = "http://www.fpml.org/FpML-5/confirmation";

/// Why a document could not be read.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum FpmlError {
    /// The text is not well-formed XML.
    Malformed(String),
    /// The root element is not in the FpML 5 confirmation namespace.
    Namespace {
        /// The namespace found, if any.
        found: Option<String>,
    },
    /// A required element is absent.
    Missing {
        /// The element looked for.
        element: String,
        /// The element it was looked for under.
        under: String,
    },
    /// An element the reader does not handle changes the economics.
    Unsupported {
        /// The element, with the value where the value is what is refused.
        element: String,
        /// The one-based stream it is in, or `None` at trade level.
        stream: Option<usize>,
    },
    /// A floating-rate index the registry does not carry.
    UnknownIndex {
        /// The FpML scheme value.
        scheme: String,
        /// The index tenor as stated.
        tenor: String,
    },
    /// An element's text is not the value its type requires.
    Value {
        /// The element.
        element: String,
        /// Its text.
        text: String,
        /// What was wrong with it.
        reason: String,
    },
    /// The stated terms could not be built into a schedule or a swap.
    Build(String),
    /// The trade read but the market could not price it.
    Pricing(String),
    /// The reporting-party selector matched no party, or more than one, or
    /// the selected party is not a party to the product.
    Party {
        /// The selector, or the selected party's id where it is not a party
        /// to the product.
        selector: String,
        /// How many parties it matched.
        matched: usize,
        /// The parties' ids in the document, or the product's parties.
        parties: Vec<String>,
    },
    /// A reference the trade makes is not in the master the caller supplied:
    /// a counterparty, a security, a credit entity.
    Reference {
        /// What kind of reference.
        kind: ReferenceKind,
        /// The identifiers it was looked up by.
        key: String,
    },
    /// A term the document restates disagrees with the master's.
    Disagrees {
        /// The element.
        field: String,
        /// The value the document states.
        stated: String,
        /// The master's value.
        master: String,
    },
}

impl fmt::Display for FpmlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(e) => write!(f, "not well-formed XML: {e}"),
            Self::Namespace { found: Some(ns) } => {
                write!(
                    f,
                    "the document is in namespace {ns}; the reader accepts {NAMESPACE}"
                )
            }
            Self::Namespace { found: None } => {
                write!(
                    f,
                    "the document declares no namespace; the reader accepts {NAMESPACE}"
                )
            }
            Self::Missing { element, under } => write!(f, "no <{element}> under <{under}>"),
            Self::Unsupported {
                element,
                stream: Some(n),
            } => write!(f, "swap stream {n}: <{element}> is not supported"),
            Self::Unsupported {
                element,
                stream: None,
            } => write!(f, "<{element}> is not supported"),
            Self::UnknownIndex { scheme, tenor } => {
                write!(
                    f,
                    "no registered index for floating rate index {scheme} at {tenor}"
                )
            }
            Self::Value {
                element,
                text,
                reason,
            } => write!(f, "<{element}> holds {text:?}: {reason}"),
            Self::Build(e) => write!(f, "{e}"),
            Self::Pricing(e) => write!(f, "the trade could not be priced: {e}"),
            Self::Party {
                selector,
                matched: 0,
                parties,
            } => write!(
                f,
                "no party matches {selector}; the parties are {}",
                parties.join(", ")
            ),
            Self::Party {
                selector,
                matched,
                parties,
            } => write!(
                f,
                "{matched} parties match {selector}; the parties are {}",
                parties.join(", ")
            ),
            Self::Reference { kind, key } => {
                write!(f, "no {} in the master for {key}", kind.label())
            }
            Self::Disagrees {
                field,
                stated,
                master,
            } => write!(f, "<{field}> states {stated}; the master holds {master}"),
        }
    }
}

impl std::error::Error for FpmlError {}

/// An [`FpmlError::Unsupported`] naming `element`, on no particular stream.
pub(super) fn unsupported(element: impl Into<String>) -> FpmlError {
    FpmlError::Unsupported {
        element: element.into(),
        stream: None,
    }
}

/// An [`FpmlError::Build`] carrying a constructor's refusal.
pub(super) fn built(e: impl std::fmt::Display) -> FpmlError {
    FpmlError::Build(e.to_string())
}

/// An element, read by the local names of its children.
#[derive(Clone, Copy, Debug)]
pub(crate) struct El<'a, 'd>(pub(crate) Node<'a, 'd>);

impl<'a, 'd> El<'a, 'd> {
    pub(crate) fn name(self) -> &'a str {
        self.0.tag_name().name()
    }

    /// The element children, in document order.
    pub(crate) fn elements(self) -> impl Iterator<Item = El<'a, 'd>> {
        self.0.children().filter(Node::is_element).map(El)
    }

    pub(crate) fn child(self, name: &str) -> Option<El<'a, 'd>> {
        self.elements().find(|c| c.name() == name)
    }

    pub(crate) fn children(self, name: &'a str) -> impl Iterator<Item = El<'a, 'd>> {
        self.elements().filter(move |c| c.name() == name)
    }

    pub(crate) fn req(self, name: &str) -> Result<El<'a, 'd>, FpmlError> {
        self.child(name).ok_or_else(|| FpmlError::Missing {
            element: name.to_string(),
            under: self.name().to_string(),
        })
    }

    pub(crate) fn has(self, name: &str) -> bool {
        self.child(name).is_some()
    }

    pub(crate) fn attr(self, name: &str) -> Option<&'a str> {
        self.0.attribute(name)
    }

    pub(crate) fn text(self) -> &'a str {
        self.0.text().unwrap_or("").trim()
    }

    pub(crate) fn date(self) -> Result<Date, FpmlError> {
        self.text()
            .parse()
            .map_err(|_| self.bad_value("not an ISO date"))
    }

    pub(crate) fn decimal(self) -> Result<f64, FpmlError> {
        self.text()
            .parse()
            .map_err(|_| self.bad_value("not a decimal"))
    }

    pub(crate) fn integer(self) -> Result<i32, FpmlError> {
        self.text()
            .parse()
            .map_err(|_| self.bad_value("not an integer"))
    }

    pub(crate) fn boolean(self) -> Result<bool, FpmlError> {
        match self.text() {
            "true" | "1" => Ok(true),
            "false" | "0" => Ok(false),
            _ => Err(self.bad_value("not a boolean")),
        }
    }

    /// A vocabulary value from the element's text, the element named on
    /// refusal.
    pub(crate) fn parse<T: std::str::FromStr>(self) -> Result<T, FpmlError>
    where
        T::Err: fmt::Display,
    {
        self.text()
            .parse()
            .map_err(|e: T::Err| self.bad_value(&e.to_string()))
    }

    /// The child's trimmed text, or a missing-element error naming the child.
    pub(crate) fn req_text(self, name: &str) -> Result<&'a str, FpmlError> {
        Ok(self.req(name)?.text())
    }

    pub(crate) fn bad_value(self, reason: &str) -> FpmlError {
        FpmlError::Value {
            element: self.name().to_string(),
            text: self.text().to_string(),
            reason: reason.to_string(),
        }
    }

    /// The child `name`, or the element `{name}Reference` points at through
    /// its `href`, searched over the whole document by `id`.
    pub(crate) fn referenced(self, name: &str) -> Result<El<'a, 'd>, FpmlError> {
        if let Some(direct) = self.child(name) {
            return Ok(direct);
        }
        let reference = format!("{name}Reference");
        let Some(href) = self.child(&reference).and_then(|r| r.attr("href")) else {
            return Err(FpmlError::Missing {
                element: name.to_string(),
                under: self.name().to_string(),
            });
        };
        self.0
            .document()
            .descendants()
            .find(|n| n.is_element() && n.attribute("id") == Some(href))
            .map(El)
            .ok_or_else(|| FpmlError::Value {
                element: reference,
                text: href.to_string(),
                reason: "no element carries that id".to_string(),
            })
    }

    /// Refuses, by name, any element child not in `allowed`.
    pub(crate) fn only(self, allowed: &[&str], stream: Option<usize>) -> Result<(), FpmlError> {
        for child in self.elements() {
            if !allowed.contains(&child.name()) {
                return Err(FpmlError::Unsupported {
                    element: format!("{}/{}", self.name(), child.name()),
                    stream,
                });
            }
        }
        Ok(())
    }
}

/// Parses `text` and checks its namespace.
pub(crate) fn parse(text: &str) -> Result<Document<'_>, FpmlError> {
    let doc = Document::parse(text).map_err(|e| FpmlError::Malformed(e.to_string()))?;
    let root = doc.root_element();
    match root.tag_name().namespace() {
        Some(NAMESPACE) => Ok(doc),
        found => Err(FpmlError::Namespace {
            found: found.map(str::to_string),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_data_refusals_name_what_they_looked_for() {
        let party = FpmlError::Party {
            selector: "LEI1".to_string(),
            matched: 2,
            parties: vec!["party1".to_string(), "party2".to_string()],
        };
        assert_eq!(
            party.to_string(),
            "2 parties match LEI1; the parties are party1, party2"
        );
        let reference = FpmlError::Reference {
            kind: ReferenceKind::Security,
            key: "US0000000011".to_string(),
        };
        assert_eq!(
            reference.to_string(),
            "no security in the master for US0000000011"
        );
        let disagrees = FpmlError::Disagrees {
            field: "couponRate".to_string(),
            stated: "0.014".to_string(),
            master: "0.015".to_string(),
        };
        assert_eq!(
            disagrees.to_string(),
            "<couponRate> states 0.014; the master holds 0.015"
        );
    }

    #[test]
    fn a_fpml_4_namespace_is_refused_by_name() {
        let text = r#"<FpML xmlns="http://www.fpml.org/2009/FpML-4-7"><trade/></FpML>"#;
        let err = parse(text).expect_err("FpML 4 is not the confirmation view");
        assert_eq!(
            err,
            FpmlError::Namespace {
                found: Some("http://www.fpml.org/2009/FpML-4-7".to_string())
            }
        );
        assert!(err.to_string().contains("FpML-4-7"), "{err}");
        assert!(err.to_string().contains(NAMESPACE), "{err}");
    }

    #[test]
    fn a_missing_element_is_named_with_its_parent() {
        let text =
            format!(r#"<dataDocument xmlns="{NAMESPACE}"><trade><swap/></trade></dataDocument>"#);
        let doc = parse(&text).unwrap();
        let swap = El(doc.root_element())
            .req("trade")
            .unwrap()
            .req("swap")
            .unwrap();
        let err = swap.req("effectiveDate").unwrap_err();
        assert_eq!(err.to_string(), "no <effectiveDate> under <swap>");
    }

    #[test]
    fn a_reference_resolves_by_id() {
        let text = format!(
            r#"<dataDocument xmlns="{NAMESPACE}"><a><businessCenters id="x"><businessCenter>GBLO</businessCenter></businessCenters></a><b><businessCentersReference href="x"/></b></dataDocument>"#
        );
        let doc = parse(&text).unwrap();
        let b = El(doc.root_element()).req("b").unwrap();
        let centres = b.referenced("businessCenters").unwrap();
        assert_eq!(centres.req_text("businessCenter").unwrap(), "GBLO");
    }
}

/// What a trade document refers to in a master the caller supplies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReferenceKind {
    /// The other party to the trade.
    Counterparty,
    /// A security: a bond, a deliverable, collateral.
    Security,
    /// The reference entity and obligation of a credit trade.
    CreditReference,
}

crate::core::vocabulary::impl_vocabulary! {
    ReferenceKind, "reference kind";
    Counterparty    => "counterparty";
    Security        => "security";
    CreditReference => "credit_reference", ["credit_entity"];
}

impl ReferenceKind {
    /// The kind in prose, as a refusal names it.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Counterparty => "counterparty",
            Self::Security => "security",
            Self::CreditReference => "credit reference",
        }
    }
}
