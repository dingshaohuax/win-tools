//! The registry operations are independent of the native window. Integration
//! tests use this same code with process-local replacements for HKCU and HKLM.
pub mod actions;
pub mod arrows;
pub mod explorer;
pub mod files;
pub mod namespace;
pub mod network;
pub mod running;
pub mod startup;
