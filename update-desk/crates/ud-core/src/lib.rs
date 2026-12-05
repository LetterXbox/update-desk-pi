//! Update Desk pure core: versions, templates, hosts, catalog and clock.
//! No I/O beyond reading catalog files.

pub mod admission;
pub mod approval;
pub mod canonical;
pub mod card;
pub mod catalog;
pub mod checker;
pub mod click;
pub mod clock;
pub mod denylist;
pub mod engine;
pub mod enrolment;
pub mod evidence;
pub mod hosts;
pub mod identity;
pub mod incident;
pub mod machine;
pub mod npm_bins;
pub mod npm_origin;
pub mod pair;
pub mod plan;
pub mod readiness;
pub mod redact;
pub mod reliability;
pub mod resource_url;
pub mod retirement;
pub mod separation;
pub mod snapshot;
pub mod status;
pub mod suggestion;
pub mod system;
pub mod templates;
pub mod update_row;
pub mod version;
