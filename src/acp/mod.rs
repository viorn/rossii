//! Agent Client Protocol (ACP) client layer.

pub mod block_mode;
pub mod blocks;
pub mod chat_context;
pub mod chat_extensions;
pub mod client;
pub mod command_complete;
pub mod custom;
pub mod extensions;
pub mod handlers;
pub mod loader;
pub mod model_options;
pub mod session_config;
pub mod session_meta;
pub mod slash_commands;
pub mod steer;
pub mod timeout_command;
pub mod timeout_state;
pub mod timeouts;
pub mod token_speed;
pub mod tool_content;
pub mod transcript;
pub mod turn_separator;

pub use client::{
    AcpClient, AcpClientOptions, AcpError, PromptHandlers, RequestClient, UpdateCallback,
};
