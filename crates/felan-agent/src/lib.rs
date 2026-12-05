//! Pi 1.7 agent lifecycle, model requests and tool execution.
mod agent;
mod contract;
mod execution;
mod run;
mod transcript;
mod validation;

pub use agent::*;
pub use contract::*;
pub use execution::{ToolInvocation, UpdateSink, run_tool_call};
pub use felan_models::{CancellationToken, StreamFn, get_default_stream_fn, set_default_stream_fn};
pub use run::{
    AgentEventStream, agent_loop, agent_loop_continue, run_agent_loop, run_agent_loop_continue,
};
