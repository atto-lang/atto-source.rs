//! Reads and checks event-sourced durable actors.
//!
//! The other files here are those of `frontend/src` in atto-source.llvm at the commit in `SOURCE`, without their tests and with
//! `super` for `crate` in their imports. There this crate depends on that one instead. Change them there: all compilers must
//! agree on this form, because they share the stored data.
// The copies follow the style of their own repository.
#![allow(dead_code, clippy::all)]

#[rustfmt::skip]
mod diag;
#[rustfmt::skip]
pub mod event_sourced;
#[rustfmt::skip]
mod lexer;

use crate::frontend::primitive_spelling;
