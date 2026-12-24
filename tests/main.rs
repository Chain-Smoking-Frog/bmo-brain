//! The crate's one test harness (bmo-chat's docs/conventions.md, 「Rust builds」): each file of tests a
//! module of it, sharing the process.

mod experience;
mod support;

mod account_service;
mod base;
mod baseline;
mod brains;
mod consolidation;
mod events;
mod fallback;
mod fixed;
mod health_command;
mod held;
mod history;
mod holder_command;
mod keys;
mod learning;
mod matching;
mod mcp;
mod misses;
mod moves;
mod naming;
mod nodes;
mod openapi;
mod orgs;
mod people;
mod readings;
mod recall;
mod recall_times;
mod removals;
mod rerank;
mod road;
mod rooms;
mod schedule_days;
mod schedule_rules;
mod scoring;
mod screen;
mod shared;
mod sheets;
mod sleep;
mod spread;
mod tending;
mod uses;
mod vectors;
