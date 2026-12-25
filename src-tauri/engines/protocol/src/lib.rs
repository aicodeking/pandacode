//! Bounded, synchronous stdio protocols shared by PandaCode and its on-demand engines.
//! Neither the GUI nor this crate needs to link either native inference library.
#![forbid(unsafe_code)]

pub mod framing;
pub mod profiler;
pub mod speech;

#[cfg(test)]
mod tests;
