//! Fixtures and helpers the `*_facts` test binaries share, one module per fixture family.
#![allow(dead_code, reason = "shared by several test binaries, each using part")]

pub mod base;
pub mod entries;
pub mod environment;
pub mod gate;
pub mod light;
pub mod reference;
pub mod rules;
pub mod t2;
