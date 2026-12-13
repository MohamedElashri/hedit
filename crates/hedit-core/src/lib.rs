//! Shared native workspace engine. No UI, SSH credentials, or renderer.
pub mod backend;
pub mod build;
pub mod document;
pub mod file_io;
pub mod folder;
pub mod git;
pub mod notebook;
pub mod project_tasks;
pub mod search;
pub mod text_encoding;
pub mod wire_path;

pub mod language_server;

pub mod lifetime;
pub mod private_io;

#[cfg(windows)]
mod windows_process;
