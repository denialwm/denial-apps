//! Exact real arithmetic engine for the calculator, based on Hans-J. Boehm's
//! *Small-Data Computing: Correct Calculator Arithmetic* (CACM 2017) and
//! *Towards an API for the Real Numbers* (PLDI 2020).

#![allow(dead_code)]
pub mod complex;
pub mod cr;
pub mod rational;
pub mod unified;

pub use complex::Complex;
pub use unified::{FormattedWindow, RealError};
