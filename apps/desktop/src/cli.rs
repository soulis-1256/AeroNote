use std::path::PathBuf;

use clap::{Parser, Subcommand};

/// `AeroNote` - local-first, plain-Markdown desktop notes app with Orbit GPUI interface,
/// pure-LAN sync, Private Vault encryption, and official MCP server.
#[derive(Debug, Parser)]
#[command(
    name = "aeronote",
    version,
    about = "AeroNote - local-first desktop notes app with local sync, private notes, and MCP"
)]
pub struct Cli {
    /// Override vault directory (defaults to `~/Documents/AeroNote`).
    #[arg(long, global = true)]
    pub vault: Option<PathBuf>,

    /// Force Expanded Studio regardless of the window preference.
    #[arg(long)]
    pub expanded: bool,

    /// Start in background tray-only mode without immediately showing a window.
    #[arg(long)]
    pub background: bool,

    /// Optional subcommand (`toggle`, `mcp`).
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// CLI subcommands supported by the `aeronote` desktop binary.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Toggle the running `AeroNote` window (bind this to a Hyprland / OS global hotkey).
    #[command(about = "Toggle the running AeroNote window (bind to a Hyprland / OS global hotkey)")]
    Toggle {
        /// Force Expanded Studio regardless of the window preference.
        #[arg(long)]
        expanded: bool,
    },
    /// Run the official `AeroNote` MCP server (stdio by default, or loopback Streamable HTTP).
    #[command(about = "Run the official AeroNote MCP server (stdio by default, or loopback HTTP)")]
    Mcp {
        /// Run over stdio (JSON-RPC 2.0 on stdin/stdout; default when `--http` is not set).
        #[arg(long)]
        stdio: bool,
        /// Bind loopback Streamable HTTP on `127.0.0.1:<port>/mcp`.
        #[arg(long)]
        http: bool,
        /// Port for loopback Streamable HTTP transport (defaults to settings value, 3737).
        #[arg(long)]
        port: Option<u16>,
    },
}
