//! Synthetic screen-content scenes and metrics used by the OPR compression experiments.
//!
//! `scenes::Scene` is a pure function of (kind, size, seed, frame index, fps): render frame N straight into a BGRA buffer
//! and ask which rectangles changed since frame N-1. Nothing depends on wall-clock time, so the same scenes can be shown
//! in a real window for live recorder benchmarks.
pub mod analyze;
pub mod avsync;
pub mod chroma;
pub mod convert;
pub mod gfx;
pub mod marker;
pub mod metrics;
pub mod scenes;
