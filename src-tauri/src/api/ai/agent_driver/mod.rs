//! Unified agent control boundary; native protocols and existing session stores
//! remain authoritative. Do not fall back between providers on an error.
pub(crate) mod session;
mod turn;
pub(crate) use turn::{prepare_interrupt, send_turn, prompt_with_file_paths, AgentTurnRequest};
pub(crate) mod failure;
pub(super) mod background;
mod dispatch;
pub(super) use dispatch::response_message;

pub(crate) mod approval;
pub(super) mod artifact_writes;

pub(crate) mod capabilities;

pub(crate) mod events;

pub(crate) mod registry;

pub(crate) mod lifecycle;
pub(crate) mod launch_args;
mod native;
pub(crate) mod native_agents;

pub(crate) mod persistence;
pub(crate) mod next_permissions;
#[cfg(test)]
pub(crate) mod queued_permission_fixture;

pub(crate) mod manual_compact;
pub(crate) mod unattended;
