//! The helpers of the lifters (DESIGN.md G1, G3c): work that a lifter does
//! not express in scalar operations, as pure helper calls of the typed IR.
//! Card C3 holds the FP helpers (`fp`). The AMOs and the CSR accesses come
//! with cards C2 and C4.

pub mod fp;
