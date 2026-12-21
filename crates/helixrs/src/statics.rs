//! Reference data — the value types and registries every priced object is built from.
//!
//! Calendars, time primitives, business-day / day-count conventions, schedule
//! generation, index definitions, named market templates, and currency/money
//! metadata. Most of it is immutable value types; the calendar and index
//! registries also hold process-wide entries registered at run time.

pub mod calc_methods;
pub mod calendars;
pub mod collateral;
pub mod conventions;
pub mod counterparty;
pub mod credit_identity;
pub mod daycounts;
pub mod imm;
pub mod indices;
pub mod listed_future;
pub mod meetings;
pub mod money;
pub mod recipes;
pub mod schedules;
pub mod securities;
pub mod security_master;
pub mod templates;
pub mod time;
