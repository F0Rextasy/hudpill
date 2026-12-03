use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

pub const DEFAULT_ADDR: &str = "127.0.0.1:47821";

#[derive(Debug, Parser)]
#[command(
    name = "hudpill",
    version,
    about = "Ultra-lightweight native Rust HUD for coding agents (Win32 floating pill + cross-OS ANSI TUI)"
)]
pub struct Cli {
    /// Local IPC address (also configurable via HUDPILL_ADDR)
    #[arg(long, global = true, env = "HUDPILL_ADDR", default_value = DEFAULT_ADDR)]
    pub addr: String,

    /// Bearer token for IPC authentication (defaults to ~/.hudpill/token or HUDPILL_TOKEN)
    #[arg(long, global = true, env = "HUDPILL_TOKEN")]
    pub token: Option<String>,

    /// Opt-in: allow `hudpill kill` RPC requests to terminate tracked local PIDs (disabled by default)
    #[arg(long, global = true)]
    pub allow_kill: bool,

    /// Opt-in: allow binding IPC server on a non-loopback address (requires bearer token)
    #[arg(long, global = true)]
    pub allow_non_loopback: bool,

    /// Force live terminal HUD mode instead of native desktop pill window
    #[arg(long)]
    pub tui: bool,

    /// Trigger a subtle native alert chime when a session enters NeedsApproval or Error
    #[arg(long, global = true)]
    pub sound: bool,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run headless local IPC server only (useful for testing or background services)
    Daemon,

    /// Emit a live agent state update to the running hudpill instance (<2ms)
    Emit {
        /// Agent name (e.g. claude, codex, opencode, cursor, antigravity)
        #[arg(long, default_value = "claude")]
        agent: String,

        /// Unique session identifier
        #[arg(long, default_value = "default")]
        session: String,

        /// Current agent state
        #[arg(long, value_enum, default_value_t = StateArg::Thinking)]
        state: StateArg,

        /// Active repository or project name
        #[arg(long)]
        repo: Option<String>,

        /// Active tool name (e.g. Bash, Edit, Read)
        #[arg(long)]
        tool: Option<String>,

        /// Short status summary shown inside the pill
        #[arg(long)]
        msg: Option<String>,

        /// Incremental input tokens consumed in this turn
        #[arg(long, default_value_t = 0)]
        tokens_in: u64,

        /// Incremental output tokens generated in this turn
        #[arg(long, default_value_t = 0)]
        tokens_out: u64,

        /// Incremental USD cost for this turn
        #[arg(long, default_value_t = 0.0)]
        cost_usd: f64,

        /// Process ID of the agent/terminal (enables one-click Focus Jump and Panic Kill)
        #[arg(long)]
        pid: Option<u32>,

        /// Parse Claude Code hook JSON directly from stdin (PermissionRequest / PreToolUse / Notification / PostToolUse / Stop)
        #[arg(long)]
        from_claude_hook: bool,

        /// Block on PermissionRequest hooks until user clicks Approve/Deny (or timeout expires; fails open)
        #[arg(long)]
        wait_approval: bool,

        /// Timeout in seconds when waiting for an interactive approval decision
        #[arg(long, default_value_t = 120)]
        approval_timeout_secs: u64,
    },

    /// Approve a pending session permission request from the CLI
    Approve {
        /// Session id to approve
        session: String,

        /// Optional note passed back to the waiting agent
        #[arg(long)]
        reason: Option<String>,
    },

    /// Deny a pending session permission request from the CLI
    Deny {
        /// Session id to deny
        session: String,

        /// Optional denial reason passed back to the waiting agent
        #[arg(long)]
        reason: Option<String>,
    },

    /// Query active agent sessions and current pill status
    Status {
        /// Output machine-readable JSON
        #[arg(long)]
        json: bool,
    },

    /// Clear completed or specific agent sessions from the pill
    Clear {
        /// Optional session id to clear (clears all finished sessions if omitted)
        #[arg(long)]
        session: Option<String>,
    },

    /// Panic Kill: terminate the tracked process for a runaway session
    Kill {
        /// Session id to terminate
        session: String,
    },

    /// Install or uninstall coding agent hooks (with automatic .bak backup)
    Hook {
        #[command(subcommand)]
        action: HookAction,
    },

    /// Diagnose token permissions, loopback IPC reachability, installed agent hooks, and UI mode
    Doctor {
        /// Output machine-readable JSON report
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum HookAction {
    /// Install hooks into a coding agent config (idempotent, creates .bak backup)
    Install {
        /// Target agent
        #[arg(value_enum)]
        target: HookTarget,

        /// Custom config path (defaults to the agent's standard config location)
        #[arg(long)]
        settings: Option<PathBuf>,
    },
    /// Remove hudpill hooks from a coding agent config
    Uninstall {
        /// Target agent
        #[arg(value_enum)]
        target: HookTarget,

        /// Custom config path (defaults to the agent's standard config location)
        #[arg(long)]
        settings: Option<PathBuf>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HookTarget {
    Claude,
    Codex,
    Opencode,
    Cursor,
    Gemini,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum StateArg {
    Idle,
    Thinking,
    NeedsApproval,
    Done,
    Error,
}
