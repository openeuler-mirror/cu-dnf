//! Package module - handles RPM package processing, NEVRA parsing, and dependency management

mod dependency;
mod nevra;


pub use dependency::{DepFlags, DepType, Dependency};



pub use nevra::{CompareFlag, Nevra};





