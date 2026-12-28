//! What the carried plugins ask of the object engine, and the parts of the
//! engine's own suite (`platform-objects`) they are tested with. Each store
//! runs what applies to it, so a suite may hold what only the other uses.

#![allow(dead_code)]

pub mod apps;
pub mod arrival_prompts;
pub mod device_pins;
pub mod field_service;
pub mod job_customer;
pub mod optional_dependencies;
pub mod progress_activities;
pub mod record_places;
pub mod reminders;
pub mod sales;
pub mod who_and_where;

use crate::conformance::{
    body, caller, codes, contacts, context, field, object, related_actions, service,
    ADMIN_PERMISSIONS,
};
