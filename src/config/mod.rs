// Copyright 2024 zhlinh and linthis Project Authors. All rights reserved.
// Use of this source code is governed by a MIT-style
// license that can be found at
//
// https://opensource.org/license/MIT
//
// The above copyright notice and this permission
// notice shall be included in all copies or
// substantial portions of the Software.

//! Configuration system for linthis with hierarchical precedence.
//!
//! This module provides configuration loading, parsing, and merging for linthis.
//! Configuration files support TOML, YAML, and JSON formats.
//!
//! ## Configuration Precedence
//!
//! Configuration is loaded and merged from multiple sources with the following precedence
//! (higher precedence overrides lower):
//!
//! 1. **CLI arguments** (highest) - Command-line flags
//! 2. **Project config** - `.linthis/config.toml` in project root
//! 3. **User config** - `~/.linthis/config.toml` for global settings
//! 4. **Built-in defaults** (lowest) - Sensible defaults
//!
//! ## Example Configuration
//!
//! ```toml
//! # .linthis/config.toml
//!
//! # Languages to check (empty = auto-detect)
//! languages = ["rust", "python"]
//!
//! # File patterns to exclude
//! excludes = ["vendor/**", "*.generated.*"]
//!
//! # Maximum cyclomatic complexity
//! max_complexity = 20
//!
//! # Rules configuration
//! [rules]
//! disable = ["E501"]
//!
//! # Language-specific settings
//! [rust]
//! max_complexity = 15
//!
//! [python]
//! excludes = ["*_test.py"]
//! ```
//!
//! ## Usage
//!
//! ```rust,no_run
//! use linthis::config::Config;
//! use std::path::Path;
//!
//! // Load merged config from all sources
//! let config = Config::load_merged(Path::new("."));
//!
//! // Load from specific file
//! let config = Config::load(Path::new(".linthis/config.toml")).unwrap();
//!
//! // Generate default config
//! let default_toml = Config::generate_default_toml();
//! ```

pub mod cli;
pub mod migrate;
pub mod resolver;

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::review::AutoFixMode;
use crate::rules::RulesConfig;

/// Main configuration structure for linthis.
///
/// Contains all configuration options for controlling lint behavior,
/// formatting, language-specific settings, and plugin configuration.
///
/// # Example
///
/// ```rust,no_run
/// use linthis::config::Config;
/// use std::path::Path;
///
/// // Load from project directory
/// let config = Config::load_merged(Path::new("."));
///
/// // Access configuration values
/// println!("Max complexity: {:?}", config.max_complexity);
/// println!("Excluded patterns: {:?}", config.excludes);
/// ```
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Config {
    /// Languages to check (empty = auto-detect)
    #[serde(default)]
    pub languages: HashSet<String>,

    /// Paths/patterns to include (glob patterns)
    #[serde(default)]
    pub includes: Vec<String>,

    /// Paths/patterns to exclude (glob patterns)
    #[serde(default, alias = "exclude")]
    pub excludes: Vec<String>,

    /// Maximum cyclomatic complexity allowed
    #[serde(default)]
    pub max_complexity: Option<u32>,

    /// Format preset to use (google, standard, airbnb)
    #[serde(default)]
    pub preset: Option<String>,

    /// Verbose output
    #[serde(default)]
    pub verbose: Option<bool>,

    /// Source configuration (compatible with CodeCC .code.yml)
    #[serde(default)]
    pub source: Option<SourceConfig>,

    /// Language-specific overrides (flattened to root level)
    #[serde(default, flatten)]
    pub language_overrides: LanguageOverrides,

    /// Plugin configuration
    #[serde(default, alias = "plugin")]
    pub plugins: Option<PluginConfig>,

    /// Plugin auto-sync configuration
    #[serde(default)]
    pub plugin_auto_sync: Option<crate::plugin::AutoSyncConfig>,

    /// Self auto-update configuration
    #[serde(default)]
    pub self_auto_update: Option<crate::self_update::SelfUpdateConfig>,

    /// Tool auto-install configuration
    #[serde(default)]
    pub tool_auto_install: Option<ToolAutoInstallConfig>,

    /// Performance settings
    #[serde(default)]
    pub performance: PerformanceConfig,

    /// Hook settings
    #[serde(default)]
    pub hook: HookConfig,

    /// Commit message validation settings
    #[serde(default)]
    pub cmsg: CmsgConfig,

    /// Custom rules, rule disable, and severity overrides
    #[serde(default)]
    pub rules: RulesConfig,

    /// AI configuration for fix suggestions
    #[serde(default)]
    pub ai: AiConfig,

    /// Code review settings
    #[serde(default)]
    pub review: ReviewConfig,

    /// Retention settings for results, backups, reviews, and cache
    #[serde(default)]
    pub retention: RetentionConfig,

    /// Checks configuration: which checks to run and per-check settings.
    ///
    /// ```toml
    /// [checks]
    /// run = ["lint"]                    # default: only lint
    /// # run = ["lint", "security", "complexity"]  # enable all
    ///
    /// [checks.security]
    /// scan_type = "sast"
    /// fail_on = "high"
    ///
    /// [checks.complexity]
    /// threshold = 15
    /// ```
    #[serde(default)]
    pub checks: ChecksConfig,
}

/// Unified fail_on level for all checks.
///
/// Controls the minimum severity that causes a non-zero exit code.
/// Default: "warning" (error→exit 1, warning→exit 3, info→exit 0).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FailOn {
    /// Only errors cause failure (exit 1)
    Error,
    /// Errors (exit 1) and warnings (exit 2) cause failure
    #[default]
    Warning,
    /// All severities cause failure
    Info,
    /// Never fail regardless of findings
    None,
}

impl std::fmt::Display for FailOn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            FailOn::Error => "error",
            FailOn::Warning => "warning",
            FailOn::Info => "info",
            FailOn::None => "none",
        })
    }
}

impl FailOn {
    /// Calculate exit code for given error/warning/info counts.
    ///
    /// Exit codes:
    /// - 0: No issues (success)
    /// - 1: Has errors
    /// - 2: Has warnings (no errors)
    /// - 3: Has info (no errors/warnings)
    /// - 4: Formatting errors (set separately, not by this method)
    pub fn exit_code(&self, errors: usize, warnings: usize, infos: usize) -> i32 {
        match self {
            FailOn::None => 0,
            FailOn::Error => {
                if errors > 0 {
                    1
                } else {
                    0
                }
            }
            FailOn::Warning => {
                if errors > 0 {
                    1
                } else if warnings > 0 {
                    2
                } else {
                    0
                }
            }
            FailOn::Info => {
                if errors > 0 {
                    1
                } else if warnings > 0 {
                    2
                } else if infos > 0 {
                    3
                } else {
                    0
                }
            }
        }
    }
}

/// Configuration for which checks to run and per-check settings — `[checks]` in TOML
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChecksConfig {
    /// Which checks to run: ["lint"] (default), ["lint", "security"], etc.
    #[serde(default = "default_checks")]
    pub run: Vec<String>,
    /// Lint check settings
    #[serde(default)]
    pub lint: Option<LintChecksConfig>,
    /// Security check settings
    #[serde(default)]
    pub security: Option<SecurityChecksConfig>,
    /// Complexity check settings
    #[serde(default)]
    pub complexity: Option<ComplexityChecksConfig>,
}

impl Default for ChecksConfig {
    fn default() -> Self {
        Self {
            run: default_checks(),
            lint: None,
            security: None,
            complexity: None,
        }
    }
}

fn default_checks() -> Vec<String> {
    vec![
        "lint".to_string(),
        "security".to_string(),
        "complexity".to_string(),
    ]
}

/// Lint check configuration — `[checks.lint]` in TOML
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LintChecksConfig {
    /// Minimum severity to fail on (default: warning)
    #[serde(default)]
    pub fail_on: Option<FailOn>,
}

/// Security check configuration — `[checks.security]` in TOML
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SecurityChecksConfig {
    /// Scan type: sca, sast, all (default: all)
    #[serde(default)]
    pub scan_type: Option<String>,
    /// Minimum severity to fail on (default: warning)
    #[serde(default)]
    pub fail_on: Option<FailOn>,
    /// Custom SAST config path
    #[serde(default)]
    pub sast_config: Option<PathBuf>,
}

/// Complexity check configuration — `[checks.complexity]` in TOML
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ComplexityChecksConfig {
    /// Cyclomatic complexity threshold for info level (default: 10)
    #[serde(default)]
    pub threshold: Option<u32>,
    /// Warning threshold (default: threshold + 10)
    #[serde(default)]
    pub warning_threshold: Option<u32>,
    /// Error threshold (default: threshold + 20)
    #[serde(default)]
    pub error_threshold: Option<u32>,
    /// Minimum severity to fail on (default: warning)
    #[serde(default)]
    pub fail_on: Option<FailOn>,
    /// Function length threshold for info level, counted in source lines with
    /// blank and comment lines excluded (default: 400)
    #[serde(default)]
    pub max_function_lines: Option<u32>,
    /// Function length warning threshold (default: max_function_lines + 50)
    #[serde(default)]
    pub max_function_lines_warning: Option<u32>,
    /// Function length error threshold (default: max_function_lines + 100)
    #[serde(default)]
    pub max_function_lines_error: Option<u32>,
}

/// Plugin configuration section
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PluginConfig {
    /// List of plugin sources in priority order (later overrides earlier)
    #[serde(default)]
    pub sources: Vec<PluginSourceConfig>,
}

/// Plugin source configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginSourceConfig {
    /// Plugin name (required for registry lookup or display)
    pub name: String,
    /// Git repository URL (optional if name is in registry)
    #[serde(default)]
    pub url: Option<String>,
    /// Git ref (tag, branch, commit hash)
    #[serde(default, rename = "ref")]
    pub git_ref: Option<String>,
    /// Whether this plugin is enabled (default: true)
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

fn default_enabled() -> bool {
    true
}

/// Performance configuration section
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PerformanceConfig {
    /// Large file threshold in bytes (default: 1MB = 1048576)
    #[serde(default = "default_large_file_threshold")]
    pub large_file_threshold: u64,
    /// Skip large files instead of warning
    #[serde(default)]
    pub skip_large_files: bool,
    /// Cache max age in days (default: 7)
    #[serde(default = "default_cache_max_age_days")]
    pub cache_max_age_days: u32,
}

impl Default for PerformanceConfig {
    fn default() -> Self {
        Self {
            large_file_threshold: default_large_file_threshold(),
            skip_large_files: false,
            cache_max_age_days: default_cache_max_age_days(),
        }
    }
}

fn default_large_file_threshold() -> u64 {
    1048576 // 1MB
}

fn default_cache_max_age_days() -> u32 {
    7
}

/// Source specification for a hook or agent plugin component.
///
/// Used in TOML as the value of `source = { ... }` inside hook/plugin entries.
/// Exactly one variant's fields must be present.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum HookSource {
    // IMPORTANT: variants are ordered most-specific → least-specific so that serde's
    // "first match wins" logic for untagged enums picks the right variant.
    // e.g. `{ plugin, file }` must be tried before `{ file }` to avoid `File` stealing it.
    /// File/directory inside a plugin fetched on-demand from a named marketplace.
    /// `{ marketplace = "corp", plugin = "linthis-official", file = "hooks/agent/plugins/lt/lint" }`
    Marketplace {
        marketplace: String,
        plugin: String,
        file: String,
    },
    /// Clone a git repository and read the given path (file or directory).
    /// `{ git = "https://github.com/org/repo.git", ref = "v1.0", path = "hooks/git/pre-commit" }`
    Git {
        git: String,
        #[serde(rename = "ref", default)]
        git_ref: Option<String>,
        path: String,
    },
    /// File/directory inside an already-cached plugin (added via `linthis plugin add`).
    /// `{ plugin = "linthis-official", file = "hooks/git/pre-commit" }`
    Plugin { plugin: String, file: String },
    /// Direct HTTP/HTTPS download (files only, not directories).
    /// `{ url = "https://example.com/hooks/pre-commit" }`
    Url { url: String },
    /// Local filesystem path relative to project root.
    /// `{ file = "hooks/git/pre-commit" }`
    File { file: String },
}

/// Custom target paths for agent plugin installation.
///
/// When present in a `HookSourceEntry`, overrides the provider-hardcoded
/// paths so that new providers (e.g. OpenClaw) can be supported without
/// changing linthis source code.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AgentTargetConfig {
    pub skills: Option<String>,
    pub memory: Option<String>,
    pub commands: Option<String>,
    pub settings: Option<String>,
}

/// A single source-mapped entry (wraps `HookSource`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookSourceEntry {
    pub source: HookSource,
    #[serde(default)]
    pub target: Option<AgentTargetConfig>,
}

/// Hook configuration section — `[hook]` in TOML.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookConfig {
    /// Hook timeout in seconds (default: 60)
    #[serde(default = "default_hook_timeout")]
    pub timeout: u32,
    /// Enable parallel execution in hooks (default: true)
    #[serde(default = "default_hook_parallel")]
    pub parallel: bool,
    /// Hook output box width (0 = auto-detect terminal width, min 50, max 120)
    #[serde(default)]
    pub output_width: Option<u32>,

    // ── Tier-2 override: marketplace URLs ────────────────────────────────
    /// Named marketplace git repositories.
    /// `[hook.marketplaces]`  key = name, value = git URL.
    /// The key `"default"` is used when no `marketplace` field is given in a source entry.
    #[serde(default)]
    pub marketplaces: HashMap<String, String>,

    // ── Tier-2 override: git hook source mappings ─────────────────────────
    /// `[hook.git]`  key = event name ("pre-commit", "commit-msg", "pre-push")
    #[serde(default)]
    pub git: HashMap<String, HookSourceEntry>,
    /// `[hook.git-with-agent]`
    #[serde(default, rename = "git-with-agent")]
    pub git_with_agent: HashMap<String, HookSourceEntry>,
    /// `[hook.prek]`
    #[serde(default)]
    pub prek: HashMap<String, HookSourceEntry>,
    /// `[hook.prek-with-agent]`
    #[serde(default, rename = "prek-with-agent")]
    pub prek_with_agent: HashMap<String, HookSourceEntry>,

    // ── Agent namespace ──────────────────────────────────────────────────
    /// `[hook.agent]` — agent plugins and skill names
    #[serde(default)]
    pub agent: AgentConfig,

    // ── Review hook configuration ────────────────────────────────────────
    /// `[hook.review]` — auto-fix mode for background/hook context
    #[serde(default)]
    pub review: HookReviewConfig,

    // ── Per-event fix mode ──────────────────────────────────────────────
    /// `[hook.pre_commit]` — pre-commit hook behavior
    #[serde(default)]
    pub pre_commit: HookEventFixConfig,
    /// `[hook.pre_push]` — pre-push hook behavior
    #[serde(default)]
    pub pre_push: HookEventFixConfig,
}

/// Agent namespace configuration — `[hook.agent]` in TOML.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AgentConfig {
    /// Provider → (plugin_id → source), `_default` is the fallback provider.
    /// `[hook.agent.plugins._default]`, `[hook.agent.plugins.claude]`, etc.
    #[serde(default)]
    pub plugins: HashMap<String, HashMap<String, HookSourceEntry>>,
    /// Custom skill directory names per hook event — `[hook.agent.skill-names]`
    #[serde(default, rename = "skill-names")]
    pub skill_names: AgentSkillNamesConfig,
}

/// Review hook configuration — `[hook.review]` in TOML.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookReviewConfig {
    /// Auto-fix mode when triggered from background/hook context (default: pr)
    #[serde(default = "default_hook_review_auto_fix_mode")]
    pub auto_fix_mode: AutoFixMode,
}

impl Default for HookReviewConfig {
    fn default() -> Self {
        Self {
            auto_fix_mode: default_hook_review_auto_fix_mode(),
        }
    }
}

fn default_hook_review_auto_fix_mode() -> AutoFixMode {
    AutoFixMode::Pr
}

/// Per-event hook fix mode configuration.
///
/// Controls how auto-format and agent fix changes are applied:
/// - `"squash"` — merge all fixes into the current commit (default for pre-commit)
/// - `"dirty"` — leave fixes in the working tree and block (default for pre-push)
/// - `"fixup"` — create a separate fixup commit for fixes
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookEventFixConfig {
    /// Fix mode: "squash", "dirty", or "fixup"
    #[serde(default = "default_fix_commit_mode_one_commit")]
    pub fix_commit_mode: String,
}

fn default_fix_commit_mode_one_commit() -> String {
    "squash".to_string()
}

/// Expand short-form `fix_commit_mode` aliases to their canonical name.
///
/// Accepted inputs (case-sensitive — CLI flags and config values are ASCII):
/// - `"s"` or `"squash"` → `"squash"`
/// - `"d"` or `"dirty"`  → `"dirty"`
/// - `"f"` or `"fixup"`  → `"fixup"`
///
/// Returns `None` for anything else — callers should surface this as a
/// validation error. The canonical form is ALWAYS the full word so
/// `config.toml` files stay self-documenting and downstream code can
/// keep comparing against `"squash" | "dirty" | "fixup"`.
pub fn expand_fix_commit_mode_alias(input: &str) -> Option<&'static str> {
    match input {
        "s" | "squash" => Some("squash"),
        "d" | "dirty" => Some("dirty"),
        "f" | "fixup" => Some("fixup"),
        _ => None,
    }
}

impl Default for HookEventFixConfig {
    fn default() -> Self {
        Self {
            fix_commit_mode: default_fix_commit_mode_one_commit(),
        }
    }
}

/// Configurable skill directory/file names for each hook event.
///
/// Allows teams to map linthis hook events to custom skill directory names
/// instead of the defaults (`lt-lint`, `lt-cmsg`, `lt-review`).
///
/// ```toml
/// [hook.agent.skill-names]
/// pre-commit = "my-team-lint"     # default: "lt-lint"
/// commit-msg = "my-team-cmsg"     # default: "lt-cmsg"
/// pre-push = "my-team-review"     # default: "lt-review"
/// ```
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AgentSkillNamesConfig {
    /// Custom skill name for the pre-commit event (default: "lt-lint")
    #[serde(default, rename = "pre-commit")]
    pub pre_commit: Option<String>,
    /// Custom skill name for the commit-msg event (default: "lt-cmsg")
    #[serde(default, rename = "commit-msg")]
    pub commit_msg: Option<String>,
    /// Custom skill name for the pre-push event (default: "lt-review")
    #[serde(default, rename = "pre-push")]
    pub pre_push: Option<String>,
}

impl Default for HookConfig {
    fn default() -> Self {
        Self {
            timeout: default_hook_timeout(),
            parallel: default_hook_parallel(),
            output_width: None,
            marketplaces: HashMap::new(),
            git: HashMap::new(),
            git_with_agent: HashMap::new(),
            prek: HashMap::new(),
            prek_with_agent: HashMap::new(),
            agent: AgentConfig::default(),
            review: HookReviewConfig::default(),
            pre_commit: HookEventFixConfig {
                fix_commit_mode: "squash".to_string(),
            },
            pre_push: HookEventFixConfig {
                fix_commit_mode: "dirty".to_string(),
            },
        }
    }
}

/// Commit message validation configuration section
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CmsgConfig {
    /// Commit message validation pattern (conventional commits by default)
    #[serde(default = "default_commit_msg_pattern")]
    pub commit_msg_pattern: String,
    /// Require ticket reference in commit messages (e.g., [JIRA-123])
    #[serde(default)]
    pub require_ticket: bool,
    /// Ticket pattern regex (e.g., r"\[\w+-\d+\]")
    #[serde(default)]
    pub ticket_pattern: Option<String>,
}

impl Default for CmsgConfig {
    fn default() -> Self {
        Self {
            commit_msg_pattern: default_commit_msg_pattern(),
            require_ticket: false,
            ticket_pattern: None,
        }
    }
}

fn default_hook_timeout() -> u32 {
    60 // 60 seconds
}

fn default_hook_parallel() -> bool {
    true
}

fn default_commit_msg_pattern() -> String {
    r"^(feat|fix|docs|style|refactor|perf|test|build|ci|chore|revert)(\(.+\))?: .{1,72}".to_string()
}

/// Code review configuration section
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewConfig {
    /// Enable review feature
    #[serde(default = "default_review_enabled")]
    pub enabled: bool,
    /// Auto-fix mode (create fix branch + PR/MR)
    #[serde(default)]
    pub auto_fix: bool,
    /// Auto-fix mode for direct usage: pr, commit, apply (default: apply)
    #[serde(default)]
    pub auto_fix_mode: AutoFixMode,
    /// AI provider override for review
    #[serde(default)]
    pub provider: Option<String>,
    /// Retention days for review artifacts
    #[serde(default = "default_retention_days")]
    pub retention_days: u32,
    /// Platform configurations
    #[serde(default)]
    pub platforms: std::collections::HashMap<String, PlatformConfig>,
    /// Reviewer configuration
    #[serde(default)]
    pub reviewers: ReviewerConfig,
    /// Notification channels
    #[serde(default)]
    pub notifications: Vec<NotificationConfig>,
}

impl Default for ReviewConfig {
    fn default() -> Self {
        Self {
            enabled: default_review_enabled(),
            auto_fix: false,
            auto_fix_mode: AutoFixMode::default(),
            provider: None,
            retention_days: default_retention_days(),
            platforms: std::collections::HashMap::new(),
            reviewers: ReviewerConfig::default(),
            notifications: Vec::new(),
        }
    }
}

fn default_review_enabled() -> bool {
    true
}

fn default_retention_days() -> u32 {
    30
}

/// Unified retention configuration for .linthis/ artifacts.
///
/// ```toml
/// [retention]
/// results = 10      # max result files (0 = unlimited)
/// backups = 5       # max backup directories (0 = unlimited)
/// reviews = 10      # max review files (0 = unlimited)
/// cache_days = 30   # max age in days for lint cache entries
/// ```
///
/// Values > 0 always keep at least 1 (the most recent).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetentionConfig {
    /// Maximum number of result files to keep (0 = unlimited)
    #[serde(default = "default_retention_results")]
    pub results: usize,
    /// Maximum number of backup directories to keep (0 = unlimited)
    #[serde(default = "default_retention_backups")]
    pub backups: usize,
    /// Maximum number of review files to keep (0 = unlimited)
    #[serde(default = "default_retention_reviews")]
    pub reviews: usize,
    /// Maximum age in days for lint cache entries
    #[serde(default = "default_retention_cache_days")]
    pub cache_days: u32,
    /// Maximum number of diff patch files to keep (0 = unlimited)
    #[serde(default = "default_retention_diffs")]
    pub diffs: usize,
}

fn default_retention_results() -> usize {
    10
}
fn default_retention_backups() -> usize {
    5
}
fn default_retention_reviews() -> usize {
    10
}
fn default_retention_cache_days() -> u32 {
    30
}
fn default_retention_diffs() -> usize {
    5
}

impl Default for RetentionConfig {
    fn default() -> Self {
        Self {
            results: default_retention_results(),
            backups: default_retention_backups(),
            reviews: default_retention_reviews(),
            cache_days: default_retention_cache_days(),
            diffs: default_retention_diffs(),
        }
    }
}

/// Platform-specific PR/MR command configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlatformConfig {
    /// Command template for creating PR/MR
    pub pr_create: String,
    /// Command template for listing PRs/MRs
    #[serde(default)]
    pub pr_list: Option<String>,
    /// Flag name for specifying reviewers
    #[serde(default = "default_reviewer_flag")]
    pub reviewer_flag: String,
    /// Install command for the CLI tool (run via sh)
    #[serde(default)]
    pub install_cmd: Option<String>,
    /// Human-readable install hint (shown when tool is missing)
    #[serde(default)]
    pub install_hint: Option<String>,
}

fn default_reviewer_flag() -> String {
    "--reviewer".to_string()
}

/// Reviewer management configuration
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ReviewerConfig {
    /// Default reviewers (platform usernames)
    #[serde(default)]
    pub default: Vec<String>,
}

/// Notification channel configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum NotificationConfig {
    /// System notification (macOS/Linux/Windows)
    #[serde(rename = "system")]
    System,
    /// Webhook notification (HTTP POST)
    #[serde(rename = "webhook")]
    Webhook {
        url: String,
        #[serde(default = "default_webhook_method")]
        method: String,
        #[serde(default)]
        headers: std::collections::HashMap<String, String>,
        #[serde(default)]
        body_template: Option<String>,
    },
    /// Custom command notification
    #[serde(rename = "custom")]
    Custom { command: String },
}

fn default_webhook_method() -> String {
    "POST".to_string()
}

/// Tool auto-install configuration
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolAutoInstallConfig {
    /// Enable/disable tool auto-install
    #[serde(default = "default_tool_auto_install_enabled")]
    pub enabled: bool,

    /// Install mode: "auto", "prompt", or "disabled"
    #[serde(default = "default_tool_auto_install_mode")]
    pub mode: String,
}

fn default_tool_auto_install_enabled() -> bool {
    true
}

fn default_tool_auto_install_mode() -> String {
    "auto".to_string()
}

impl Default for ToolAutoInstallConfig {
    fn default() -> Self {
        Self {
            enabled: default_tool_auto_install_enabled(),
            mode: default_tool_auto_install_mode(),
        }
    }
}

/// AI configuration section
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AiConfig {
    /// AI provider to use: claude, claude-cli, codebuddy, codebuddy-cli, openai,
    /// codex-cli, gemini, gemini-cli, local, mock, or a custom provider name
    #[serde(default)]
    pub provider: Option<String>,
    /// Model name to use (overrides provider default)
    #[serde(default)]
    pub model: Option<String>,
    /// Maximum tokens for AI response
    #[serde(default)]
    pub max_tokens: Option<u32>,
    /// Temperature for AI generation (0.0 - 1.0)
    #[serde(default)]
    pub temperature: Option<f32>,
    /// Request timeout in seconds
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    /// Custom provider definitions (CLI or API)
    #[serde(default)]
    pub custom_providers: std::collections::HashMap<String, CustomProvider>,
}

/// Custom provider configuration.
///
/// Supports CLI providers, API providers, or both:
///
/// ## CLI provider with cli_style
/// ```toml
/// [ai.custom_providers.longcat]
/// kind = "cli"
/// command = "longcat"
/// cli_style = "claude"  # claude, codex, gemini
/// ```
///
/// ## CLI provider with custom args
/// ```toml
/// [ai.custom_providers.mybot]
/// kind = "cli"
/// command = "mybot"
/// prompt_args = ["ask", "--no-interactive"]
/// fix_args = ["ask", "--no-interactive", "--auto-approve"]
/// system_prompt_arg = "--system"
/// ```
///
/// ## API provider (OpenAI-compatible)
/// ```toml
/// [ai.custom_providers.deepseek]
/// kind = "api"
/// api_style = "openai"  # openai, anthropic, gemini
/// endpoint = "https://api.deepseek.com/v1/chat/completions"
/// api_key_env = "DEEPSEEK_API_KEY"
/// model = "deepseek-chat"
/// ```
///
/// `cli_style` can be combined with custom args (custom args override style defaults).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomProvider {
    /// Provider kind: "cli" or "api" (default: "cli")
    #[serde(default = "default_provider_kind")]
    pub kind: String,

    // --- CLI fields ---
    /// CLI command name (e.g., "longcat")
    #[serde(default)]
    pub command: Option<String>,
    /// CLI style to base args on: "claude", "codex", "gemini"
    #[serde(default)]
    pub cli_style: Option<String>,
    /// Args for prompt mode (non-interactive completion).
    /// The prompt text is appended as the last argument.
    #[serde(default)]
    pub prompt_args: Option<Vec<String>>,
    /// Args for fix mode (direct file editing with tools).
    /// The prompt text is appended as the last argument.
    #[serde(default)]
    pub fix_args: Option<Vec<String>>,
    /// Argument name for passing system prompt (e.g., "--system-prompt")
    #[serde(default)]
    pub system_prompt_arg: Option<String>,

    // --- API fields ---
    /// API style: "openai", "anthropic", "gemini" (determines request/response format)
    #[serde(default)]
    pub api_style: Option<String>,
    /// API endpoint URL
    #[serde(default)]
    pub endpoint: Option<String>,
    /// Model name
    #[serde(default)]
    pub model: Option<String>,

    // --- Common fields ---
    /// Environment variable name for API key (for availability detection and auth)
    #[serde(default)]
    pub api_key_env: Option<String>,
    /// Fallback provider name when this one is unavailable
    #[serde(default)]
    pub fallback: Option<String>,
}

fn default_provider_kind() -> String {
    "cli".to_string()
}

/// Source path configuration (CodeCC compatibility)
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SourceConfig {
    /// Test source patterns to exclude
    #[serde(default)]
    pub test_source: PathPatterns,

    /// Auto-generated source patterns to exclude
    #[serde(default)]
    pub auto_generate_source: PathPatterns,

    /// Third-party source patterns to exclude
    #[serde(default)]
    pub third_party_source: PathPatterns,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PathPatterns {
    /// Regex patterns for file paths
    #[serde(default)]
    pub filepath_regex: Vec<String>,
}

/// Language-specific configuration overrides
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LanguageOverrides {
    #[serde(default)]
    pub rust: Option<LanguageConfig>,
    #[serde(default)]
    pub python: Option<LanguageConfig>,
    #[serde(default)]
    pub typescript: Option<LanguageConfig>,
    #[serde(default)]
    pub javascript: Option<LanguageConfig>,
    #[serde(default)]
    pub go: Option<LanguageConfig>,
    #[serde(default)]
    pub java: Option<LanguageConfig>,
    #[serde(default)]
    pub cpp: Option<CppLanguageConfig>,
    #[serde(default, alias = "objectivec")]
    pub oc: Option<CppLanguageConfig>,
}

/// Per-language configuration
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LanguageConfig {
    /// Additional exclusion patterns for this language
    #[serde(default, alias = "exclude")]
    pub excludes: Vec<String>,
    /// Enable/disable this language
    #[serde(default)]
    pub enabled: Option<bool>,
    /// Max complexity override
    #[serde(default)]
    pub max_complexity: Option<u32>,
    /// Language-specific rules configuration
    #[serde(default)]
    pub rules: Option<RulesConfig>,
}

/// C/C++/Objective-C language configuration with cpplint support
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CppLanguageConfig {
    /// Additional exclusion patterns for this language
    #[serde(default, alias = "exclude")]
    pub excludes: Vec<String>,
    /// Enable/disable this language
    #[serde(default)]
    pub enabled: Option<bool>,
    /// Max complexity override
    #[serde(default)]
    pub max_complexity: Option<u32>,
    /// Cpplint line length (default: 80)
    #[serde(default)]
    pub linelength: Option<u32>,
    /// Cpplint filter rules (e.g., "-build/c++11,-build/header_guard")
    #[serde(default)]
    pub cpplint_filter: Option<String>,
    /// Clang-tidy checks to ignore (e.g., ["clang-analyzer-osx.cocoa.RetainCount"])
    #[serde(default)]
    pub clang_tidy_ignored_checks: Option<Vec<String>>,
    /// Max method/function SLOC (non-blank, non-comment lines) for method length checks.
    /// Only applied to Objective-C files; has no effect for C++ files.
    /// When `None`, the checker uses its built-in default (80).
    #[serde(default)]
    pub fn_length: Option<u32>,
    /// Language-specific rules configuration
    #[serde(default)]
    pub rules: Option<RulesConfig>,
}


/// Every merge below follows the same rule: a value that differs from the
/// built-in default came from the file being merged in, so it wins.
/// Collections extend rather than replace.
impl PerformanceConfig {
    fn merge(&mut self, other: Self) {
        let d = Self::default();
        if other.large_file_threshold != d.large_file_threshold {
            self.large_file_threshold = other.large_file_threshold;
        }
        if other.skip_large_files != d.skip_large_files {
            self.skip_large_files = other.skip_large_files;
        }
        if other.cache_max_age_days != d.cache_max_age_days {
            self.cache_max_age_days = other.cache_max_age_days;
        }
    }
}

impl CmsgConfig {
    fn merge(&mut self, other: Self) {
        let d = Self::default();
        if other.commit_msg_pattern != d.commit_msg_pattern {
            self.commit_msg_pattern = other.commit_msg_pattern;
        }
        if other.require_ticket != d.require_ticket {
            self.require_ticket = other.require_ticket;
        }
        if other.ticket_pattern.is_some() {
            self.ticket_pattern = other.ticket_pattern;
        }
    }
}

impl AiConfig {
    fn merge(&mut self, other: Self) {
        if other.provider.is_some() {
            self.provider = other.provider;
        }
        if other.model.is_some() {
            self.model = other.model;
        }
        if other.max_tokens.is_some() {
            self.max_tokens = other.max_tokens;
        }
        if other.temperature.is_some() {
            self.temperature = other.temperature;
        }
        if other.timeout_secs.is_some() {
            self.timeout_secs = other.timeout_secs;
        }
        self.custom_providers.extend(other.custom_providers);
    }
}

impl ReviewerConfig {
    fn merge(&mut self, other: Self) {
        if !other.default.is_empty() {
            self.default = other.default;
        }
    }
}

impl ReviewConfig {
    fn merge(&mut self, other: Self) {
        let d = Self::default();
        if other.enabled != d.enabled {
            self.enabled = other.enabled;
        }
        if other.auto_fix != d.auto_fix {
            self.auto_fix = other.auto_fix;
        }
        if other.auto_fix_mode != d.auto_fix_mode {
            self.auto_fix_mode = other.auto_fix_mode;
        }
        if other.provider.is_some() {
            self.provider = other.provider;
        }
        if other.retention_days != d.retention_days {
            self.retention_days = other.retention_days;
        }
        self.platforms.extend(other.platforms);
        self.reviewers.merge(other.reviewers);
        if !other.notifications.is_empty() {
            self.notifications = other.notifications;
        }
    }
}

impl RetentionConfig {
    fn merge(&mut self, other: Self) {
        let d = Self::default();
        if other.results != d.results {
            self.results = other.results;
        }
        if other.backups != d.backups {
            self.backups = other.backups;
        }
        if other.reviews != d.reviews {
            self.reviews = other.reviews;
        }
        if other.cache_days != d.cache_days {
            self.cache_days = other.cache_days;
        }
        if other.diffs != d.diffs {
            self.diffs = other.diffs;
        }
    }
}

impl LintChecksConfig {
    fn merge(&mut self, other: Self) {
        if other.fail_on.is_some() {
            self.fail_on = other.fail_on;
        }
    }
}

impl SecurityChecksConfig {
    fn merge(&mut self, other: Self) {
        if other.scan_type.is_some() {
            self.scan_type = other.scan_type;
        }
        if other.fail_on.is_some() {
            self.fail_on = other.fail_on;
        }
        if other.sast_config.is_some() {
            self.sast_config = other.sast_config;
        }
    }
}

impl ComplexityChecksConfig {
    fn merge(&mut self, other: Self) {
        if other.threshold.is_some() {
            self.threshold = other.threshold;
        }
        if other.warning_threshold.is_some() {
            self.warning_threshold = other.warning_threshold;
        }
        if other.error_threshold.is_some() {
            self.error_threshold = other.error_threshold;
        }
        if other.fail_on.is_some() {
            self.fail_on = other.fail_on;
        }
        if other.max_function_lines.is_some() {
            self.max_function_lines = other.max_function_lines;
        }
        if other.max_function_lines_warning.is_some() {
            self.max_function_lines_warning = other.max_function_lines_warning;
        }
        if other.max_function_lines_error.is_some() {
            self.max_function_lines_error = other.max_function_lines_error;
        }
    }
}

impl ChecksConfig {
    fn merge(&mut self, other: Self) {
        if other.run != default_checks() {
            self.run = other.run;
        }
        merge_section(&mut self.lint, other.lint);
        merge_section(&mut self.security, other.security);
        merge_section(&mut self.complexity, other.complexity);
    }
}

/// Merge an optional section: present on both sides means field-by-field.
fn merge_section<T: SectionMerge>(slot: &mut Option<T>, other: Option<T>) {
    match (slot.as_mut(), other) {
        (Some(existing), Some(other)) => existing.merge_from(other),
        (None, other @ Some(_)) => *slot = other,
        (_, None) => {}
    }
}

/// Lets `merge_section` call the inherent `merge` of each section type.
trait SectionMerge {
    fn merge_from(&mut self, other: Self);
}

macro_rules! impl_section_merge {
    ($($t:ty),+ $(,)?) => {
        $(impl SectionMerge for $t {
            fn merge_from(&mut self, other: Self) {
                self.merge(other);
            }
        })+
    };
}

impl_section_merge!(LintChecksConfig, SecurityChecksConfig, ComplexityChecksConfig);

impl LanguageOverrides {
    /// Merge another LanguageOverrides into this one
    pub fn merge(&mut self, other: LanguageOverrides) {
        macro_rules! merge_lang {
            ($field:ident) => {
                if other.$field.is_some() {
                    self.$field = other.$field;
                }
            };
        }

        merge_lang!(rust);
        merge_lang!(python);
        merge_lang!(typescript);
        merge_lang!(javascript);
        merge_lang!(go);
        merge_lang!(java);
        merge_lang!(cpp);
        merge_lang!(oc);
    }
}

/// Known configuration field names for suggestions
const KNOWN_FIELDS: &[&str] = &[
    "languages",
    "includes",
    "excludes",
    "max_complexity",
    "preset",
    "verbose",
    "quiet",
    "plugins",
    "self_auto_update",
    "plugin_auto_sync",
    "tool_auto_install",
    "rules",
    "rust",
    "python",
    "go",
    "typescript",
    "javascript",
    "java",
    "cpp",
    "oc",
];

impl Config {
    /// Create a new empty configuration
    pub fn new() -> Self {
        Self::default()
    }

    /// Load configuration from a file
    pub fn load(path: &Path) -> crate::Result<Self> {
        let content = std::fs::read_to_string(path).map_err(|e| {
            crate::LintisError::Config(format!(
                "Failed to read config file '{}': {}",
                path.display(),
                e
            ))
        })?;

        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");

        match ext {
            "yml" | "yaml" => serde_yaml::from_str(&content)
                .map_err(|e| crate::LintisError::Config(format_yaml_error(path, &e))),
            "toml" => toml::from_str(&content)
                .map_err(|e| crate::LintisError::Config(format_toml_error(path, &content, &e))),
            "json" => serde_json::from_str(&content)
                .map_err(|e| crate::LintisError::Config(format_json_error(path, &e))),
            _ => Err(crate::LintisError::Config(format!(
                "Unsupported config format: '{}'\n\nSupported formats: toml, yaml, json",
                ext
            ))),
        }
    }

    /// Load built-in default configuration
    pub fn built_in_defaults() -> Self {
        Config {
            max_complexity: Some(20),
            ..Default::default()
        }
    }

    /// Warn that a config file exists but could not be parsed.
    ///
    /// A config that fails to deserialize is dropped and the built-in defaults
    /// take over. Staying silent about that is dangerous: custom rules, check
    /// selection and hook settings all stop applying while the run still
    /// reports success. One bad value (e.g. `diffs = "5"` where a number is
    /// expected) disables the whole file, so the path and reason must be shown.
    fn warn_unparsable_config(path: &Path, err: &crate::LintisError) {
        // `load_merged` reads each layer more than once (plugin pre-pass, then the
        // real merge), so warn once per path per process.
        static WARNED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<PathBuf>>> =
            std::sync::OnceLock::new();
        let warned = WARNED.get_or_init(Default::default);
        if let Ok(mut seen) = warned.lock() {
            if !seen.insert(path.to_path_buf()) {
                return;
            }
        }

        eprintln!(
            "\x1b[33mWarning\x1b[0m: ignoring config {} ({}). \
             Its settings are NOT applied — built-in defaults are used instead.",
            path.display(),
            err
        );
    }

    /// Load user-level configuration from ~/.linthis/config.toml
    pub fn load_user_config() -> Option<Self> {
        let home = crate::utils::home_dir()?;
        let config_path = home.join(".linthis").join("config.toml");
        if !config_path.exists() {
            return None;
        }
        match Self::load(&config_path) {
            Ok(config) => Some(config),
            Err(e) => {
                Self::warn_unparsable_config(&config_path, &e);
                None
            }
        }
    }

    /// Load project-level configuration from the given directory
    /// Searches for .linthis/config.toml in the start directory and parent directories
    pub fn load_project_config(start_dir: &Path) -> Option<Self> {
        let mut current = start_dir.to_path_buf();
        loop {
            let config_path = current.join(".linthis").join("config.toml");
            if config_path.exists() {
                match Self::load(&config_path) {
                    Ok(config) => return Some(config),
                    Err(e) => Self::warn_unparsable_config(&config_path, &e),
                }
            }

            if !current.pop() {
                break;
            }
        }

        None
    }

    /// Merge another configuration into this one.
    /// Values from `other` override values in `self`.
    ///
    /// `other` is destructured exhaustively on purpose: adding a field to
    /// `Config` then becomes a compile error here instead of a section that
    /// silently stops applying. `[checks]`, `[cmsg]`, `[review]`,
    /// `[retention]`, `[ai]`, `[performance]` and the auto-update toggles were
    /// all dropped this way — set in a project config or contributed by a
    /// plugin, and never seen by anything downstream of `load_merged`.
    pub fn merge(&mut self, other: Config) {
        let Config {
            languages,
            includes,
            excludes,
            max_complexity,
            preset,
            verbose,
            source,
            language_overrides,
            plugins,
            plugin_auto_sync,
            self_auto_update,
            tool_auto_install,
            performance,
            hook,
            cmsg,
            rules,
            ai,
            review,
            retention,
            checks,
        } = other;

        // Merge languages
        if !languages.is_empty() {
            self.languages = languages;
        }

        // Merge include/exclude patterns (append, don't replace)
        self.includes.extend(includes);
        self.excludes.extend(excludes);

        // Override scalar values
        if max_complexity.is_some() {
            self.max_complexity = max_complexity;
        }
        if preset.is_some() {
            self.preset = preset;
        }
        if verbose.is_some() {
            self.verbose = verbose;
        }
        if source.is_some() {
            self.source = source;
        }
        if plugins.is_some() {
            self.plugins = plugins;
        }
        if plugin_auto_sync.is_some() {
            self.plugin_auto_sync = plugin_auto_sync;
        }
        if self_auto_update.is_some() {
            self.self_auto_update = self_auto_update;
        }
        if tool_auto_install.is_some() {
            self.tool_auto_install = tool_auto_install;
        }

        // Merge nested sections
        self.language_overrides.merge(language_overrides);
        self.rules.merge(rules);
        self.performance.merge(performance);
        self.cmsg.merge(cmsg);
        self.ai.merge(ai);
        self.review.merge(review);
        self.retention.merge(retention);
        self.checks.merge(checks);

        // Merge hook configuration (other's entries override self's on conflict)
        if !hook.marketplaces.is_empty() {
            self.hook.marketplaces.extend(hook.marketplaces);
        }
        if !hook.git.is_empty() {
            self.hook.git.extend(hook.git);
        }
        if !hook.git_with_agent.is_empty() {
            self.hook.git_with_agent.extend(hook.git_with_agent);
        }
        if !hook.prek.is_empty() {
            self.hook.prek.extend(hook.prek);
        }
        if !hook.prek_with_agent.is_empty() {
            self.hook.prek_with_agent.extend(hook.prek_with_agent);
        }
        // Merge agent plugins: per-provider maps
        for (provider, plugins) in hook.agent.plugins {
            self.hook
                .agent
                .plugins
                .entry(provider)
                .or_default()
                .extend(plugins);
        }
        if hook.timeout != default_hook_timeout() {
            self.hook.timeout = hook.timeout;
        }

        // Merge per-event fix_commit_mode
        if hook.pre_commit.fix_commit_mode != default_fix_commit_mode_one_commit() {
            self.hook.pre_commit.fix_commit_mode = hook.pre_commit.fix_commit_mode;
        }
        if hook.pre_push.fix_commit_mode != default_fix_commit_mode_one_commit() {
            self.hook.pre_push.fix_commit_mode = hook.pre_push.fix_commit_mode;
        }
    }

    /// Get plugin sources from config, converting to PluginSource type
    pub fn get_plugin_sources(&self) -> Vec<crate::plugin::PluginSource> {
        self.plugins
            .as_ref()
            .map(|p| {
                p.sources
                    .iter()
                    .map(|s| crate::plugin::PluginSource {
                        name: s.name.clone(),
                        url: s.url.clone(),
                        git_ref: s.git_ref.clone(),
                        enabled: s.enabled,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Load linthis.toml from a plugin's cache directory.
    /// Returns None if the plugin has no linthis.toml or the file can't be parsed.
    fn load_plugin_linthis_toml(source: &crate::plugin::PluginSource) -> Option<Self> {
        use crate::plugin::PluginCache;
        // Allow test override via env var LINTHIS_TEST_PLUGIN_CACHE_DIR
        let cache = if let Ok(dir) = std::env::var("LINTHIS_TEST_PLUGIN_CACHE_DIR") {
            PluginCache::with_dir(std::path::PathBuf::from(dir))
        } else {
            PluginCache::new().ok()?
        };
        let url = source.url.as_ref()?;
        let cache_path = cache.cached_path_for_url(url);
        let linthis_toml = cache_path.join("linthis.toml");
        if linthis_toml.exists() {
            Self::load(&linthis_toml).ok()
        } else {
            None
        }
    }

    /// The config every entry point should use: the merged chain rooted at the
    /// current project.
    ///
    /// Subcommands that assemble their own settings must come through here.
    /// `linthis security` and `linthis complexity` used to start from built-in
    /// defaults instead, so a setting in `.linthis/config.toml` — or one a
    /// plugin contributed — applied when the check ran inside `linthis -i` but
    /// was ignored when the same check was run standalone.
    pub fn load_for_cwd() -> Self {
        Self::load_merged(&crate::utils::get_project_root())
    }

    /// Load and merge configuration from all sources with proper precedence.
    ///
    /// Priority chain (lowest to highest):
    ///   built-in defaults
    ///     → global plugin linthis.toml  (from plugins in ~/.linthis/config.toml)
    ///     → project plugin linthis.toml (from plugins in .linthis/config.toml)
    ///     → ~/.linthis/config.toml      (user config — overrides plugin)
    ///     → .linthis/config.toml        (project config — highest)
    pub fn load_merged(project_dir: &Path) -> Self {
        let mut config = Self::built_in_defaults();

        // Pre-pass: quick-load plugin sources from user/project configs (before full merge)
        // This avoids the chicken-and-egg problem: plugins contribute to config,
        // but we need config to know which plugins are active.
        let global_plugin_sources = Self::load_user_config()
            .map(|c| c.get_plugin_sources())
            .unwrap_or_default();
        let project_plugin_sources = Self::load_project_config(project_dir)
            .map(|c| c.get_plugin_sources())
            .unwrap_or_default();

        // Layer: Global plugin linthis.toml (lowest plugin priority)
        for source in &global_plugin_sources {
            if let Some(plugin_config) = Self::load_plugin_linthis_toml(source) {
                config.merge(plugin_config);
            }
        }

        // Layer: Project plugin linthis.toml (higher than global plugin)
        for source in &project_plugin_sources {
            if let Some(plugin_config) = Self::load_plugin_linthis_toml(source) {
                config.merge(plugin_config);
            }
        }

        // Layer: User config (~/.linthis/config.toml) — overrides plugin
        if let Some(user_config) = Self::load_user_config() {
            config.merge(user_config);
        }

        // Layer: Project config (.linthis/config.toml) — highest priority
        if let Some(project_config) = Self::load_project_config(project_dir) {
            config.merge(project_config);
        }

        config
    }

    /// Return the ordered list of config file paths that are actually loaded
    /// by [`load_merged`], from lowest to highest priority.
    ///
    /// Only paths that exist on disk are included.  Built-in defaults have no
    /// file path and are therefore not listed.
    pub fn get_active_config_paths(project_dir: &Path) -> Vec<std::path::PathBuf> {
        use crate::plugin::PluginCache;
        let mut paths = Vec::new();

        let global_plugin_sources = Self::load_user_config()
            .map(|c| c.get_plugin_sources())
            .unwrap_or_default();
        let project_plugin_sources = Self::load_project_config(project_dir)
            .map(|c| c.get_plugin_sources())
            .unwrap_or_default();

        let cache_opt = if let Ok(dir) = std::env::var("LINTHIS_TEST_PLUGIN_CACHE_DIR") {
            Some(PluginCache::with_dir(std::path::PathBuf::from(dir)))
        } else {
            PluginCache::new().ok()
        };

        let mut seen = std::collections::HashSet::new();
        let mut push_unique = |paths: &mut Vec<_>, p: std::path::PathBuf| {
            if seen.insert(p.clone()) {
                paths.push(p);
            }
        };

        for source in global_plugin_sources
            .iter()
            .chain(project_plugin_sources.iter())
        {
            if let (Some(cache), Some(url)) = (cache_opt.as_ref(), source.url.as_ref()) {
                let p = cache.cached_path_for_url(url).join("linthis.toml");
                if p.exists() {
                    push_unique(&mut paths, p);
                }
            }
        }

        if let Some(home) = crate::utils::home_dir() {
            let p = home.join(".linthis").join("config.toml");
            if p.exists() {
                push_unique(&mut paths, p);
            }
        }

        let mut current = project_dir.to_path_buf();
        loop {
            let p = current.join(".linthis").join("config.toml");
            if p.exists() {
                push_unique(&mut paths, p);
                break;
            }
            if !current.pop() {
                break;
            }
        }

        paths
    }

    /// Generate a default configuration file content
    pub fn generate_default_toml() -> String {
        r#"# Linthis Configuration
# See https://github.com/zhlinh/linthis for documentation

# Languages to check (empty = auto-detect all supported languages)
# languages = ["rust", "python", "typescript"]

# Files or directories to include (glob patterns)
# includes = ["src/**", "lib/**"]

# Patterns to exclude (in addition to defaults)
excludes = []

# Maximum cyclomatic complexity allowed
max_complexity = 20

# Format preset: "google", "standard", or "airbnb"
# preset = "google"

# Plugin configuration
# [plugins]
# sources = [
#     { name = "official" },
#     { name = "myplugin", url = "https://github.com/zhlinh/linthis-plugin.git", ref = "main" }
# ]

# Rules configuration
# [rules]
# disable = ["E501", "whitespace/*"]  # Disable specific rules or prefixes
#
# [rules.severity]
# "W0612" = "error"  # Override severity (error, warning, info, off)
#
# [[rules.custom]]
# code = "custom/no-todo"
# pattern = "TODO|FIXME"
# message = "Found TODO/FIXME comment"
# severity = "warning"
# suggestion = "Address or convert to tracking issue"

# Language-specific overrides
# [rust]
# max_complexity = 15

# [python]
# excludes = ["*_test.py"]

# Tool auto-install configuration
# [tool_auto_install]
# enabled = true
# mode = "auto"    # auto = install silently (default); prompt = ask before installing; disabled = never install

# Objective-C specific overrides
# [oc]
# fn_length = 80   # Max method SLOC (non-blank, non-comment lines). Default: 80.
"#
        .to_string()
    }

    /// Get the path for a new project config file
    pub fn project_config_path(project_dir: &Path) -> PathBuf {
        project_dir.join(".linthis").join("config.toml")
    }
}

/// Format a TOML error with helpful context and suggestions
fn format_toml_error(path: &Path, content: &str, err: &toml::de::Error) -> String {
    let mut msg = format!("Invalid TOML in '{}'", path.display());

    // Try to extract line information from the error message
    let err_str = err.to_string();

    // Check for unknown field errors
    if err_str.contains("unknown field") {
        if let Some(field) = extract_unknown_field(&err_str) {
            msg.push_str(&format!("\n\nUnknown field: '{}'", field));

            // Suggest similar field names
            if let Some(suggestion) = find_similar_field(&field, KNOWN_FIELDS) {
                msg.push_str(&format!("\n\nDid you mean: '{}'?", suggestion));
            } else {
                msg.push_str("\n\nValid top-level fields: languages, includes, excludes, preset, verbose, quiet, plugins");
            }
        }
    }

    // Try to extract line number from error message
    // TOML errors often include "at line X column Y" or similar patterns
    if let Some(line_info) = extract_line_from_error(&err_str) {
        msg.push_str(&format!("\n\nError at line {}", line_info));

        // Show the problematic line if we can parse the line number
        if let Ok(line_num) = line_info.parse::<usize>() {
            if let Some(line) = content.lines().nth(line_num.saturating_sub(1)) {
                msg.push_str(&format!(":\n  {} | {}", line_num, line.trim()));
            }
        }
    }

    // Add the original error message
    msg.push_str(&format!("\n\nDetails: {}", err));

    // Add hint for common issues
    msg.push_str(&format!("\n\nHint: {}", get_toml_hint(&err_str)));

    msg
}

/// Extract line number from error message
fn extract_line_from_error(err_str: &str) -> Option<String> {
    // Pattern: "at line X" or "line X"
    let patterns = ["at line ", "line "];
    for pattern in patterns {
        if let Some(start) = err_str.find(pattern) {
            let remaining = &err_str[start + pattern.len()..];
            let end = remaining
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(remaining.len());
            if end > 0 {
                return Some(remaining[..end].to_string());
            }
        }
    }
    None
}

/// Format a YAML error with helpful context
fn format_yaml_error(path: &Path, err: &serde_yaml::Error) -> String {
    let mut msg = format!("Invalid YAML in '{}'", path.display());

    if let Some(location) = err.location() {
        msg.push_str(&format!(
            "\n\nError at line {}, column {}",
            location.line(),
            location.column()
        ));
    }

    msg.push_str(&format!("\n\nDetails: {}", err));
    msg.push_str("\n\nHint: Check indentation and ensure proper YAML syntax");

    msg
}

/// Format a JSON error with helpful context
fn format_json_error(path: &Path, err: &serde_json::Error) -> String {
    let mut msg = format!("Invalid JSON in '{}'", path.display());

    msg.push_str(&format!(
        "\n\nError at line {}, column {}",
        err.line(),
        err.column()
    ));

    msg.push_str(&format!("\n\nDetails: {}", err));
    msg.push_str("\n\nHint: Check for missing commas, unclosed brackets, or trailing commas");

    msg
}

/// Extract the unknown field name from a TOML error message
fn extract_unknown_field(err_str: &str) -> Option<String> {
    // Pattern: "unknown field `fieldname`"
    if let Some(start) = err_str.find("unknown field `") {
        let remaining = &err_str[start + 15..];
        if let Some(end) = remaining.find('`') {
            return Some(remaining[..end].to_string());
        }
    }
    None
}

/// Find a similar field name using Levenshtein distance
fn find_similar_field(input: &str, candidates: &[&str]) -> Option<String> {
    let input_lower = input.to_lowercase();
    let mut best_match = None;
    let mut best_distance = usize::MAX;

    for &candidate in candidates {
        let distance = levenshtein_distance(&input_lower, &candidate.to_lowercase());
        // Only suggest if the distance is small (max 3 edits)
        if distance < best_distance && distance <= 3 {
            best_distance = distance;
            best_match = Some(candidate.to_string());
        }
    }

    best_match
}

/// Calculate Levenshtein distance between two strings
#[allow(clippy::needless_range_loop)]
fn levenshtein_distance(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let m = a_chars.len();
    let n = b_chars.len();

    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }

    let mut dp = vec![vec![0usize; n + 1]; m + 1];

    for i in 0..=m {
        dp[i][0] = i;
    }
    for j in 0..=n {
        dp[0][j] = j;
    }

    for i in 1..=m {
        for j in 1..=n {
            let cost = if a_chars[i - 1] == b_chars[j - 1] {
                0
            } else {
                1
            };
            dp[i][j] = (dp[i - 1][j] + 1)
                .min(dp[i][j - 1] + 1)
                .min(dp[i - 1][j - 1] + cost);
        }
    }

    dp[m][n]
}

/// Get a helpful hint based on the error type
fn get_toml_hint(err_str: &str) -> &'static str {
    if err_str.contains("expected") && err_str.contains("found") {
        "Check the value type - strings need quotes, arrays use [], tables use [section]"
    } else if err_str.contains("missing field") {
        "Some required fields may be missing from your configuration"
    } else if err_str.contains("duplicate key") {
        "Remove the duplicate field definition"
    } else if err_str.contains("invalid type") {
        "Check that the value type matches what's expected (string, number, boolean, array, etc.)"
    } else if err_str.contains("unknown field") {
        "Check spelling or remove the unrecognized field"
    } else {
        "Run 'linthis init' to generate a valid configuration file"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_carries_every_section() {
        // Each of these used to be dropped on the floor by merge, so a value
        // set in a project config or contributed by a plugin never applied.
        let mut base = Config::default();
        let mut other = Config::default();
        other.cmsg.commit_msg_pattern = "^ZZZ: ".to_string();
        other.retention.results = 42;
        other.performance.cache_max_age_days = 99;
        other.ai.provider = Some("acme".to_string());
        other.review.retention_days = 3;
        other.checks.complexity = Some(ComplexityChecksConfig {
            threshold: Some(3),
            ..Default::default()
        });

        base.merge(other);

        assert_eq!(base.cmsg.commit_msg_pattern, "^ZZZ: ");
        assert_eq!(base.retention.results, 42);
        assert_eq!(base.performance.cache_max_age_days, 99);
        assert_eq!(base.ai.provider.as_deref(), Some("acme"));
        assert_eq!(base.review.retention_days, 3);
        assert_eq!(
            base.checks.complexity.and_then(|c| c.threshold),
            Some(3),
            "checks section must survive the merge"
        );
    }

    #[test]
    fn merge_keeps_defaults_when_other_is_untouched() {
        let mut base = Config::default();
        base.cmsg.commit_msg_pattern = "^KEEP: ".to_string();
        base.retention.results = 7;

        base.merge(Config::default());

        assert_eq!(base.cmsg.commit_msg_pattern, "^KEEP: ");
        assert_eq!(base.retention.results, 7);
    }

    use super::*;

    #[test]
    fn one_bad_value_voids_the_whole_config_file() {
        // Guards the failure mode `warn_unparsable_config` exists to surface:
        // `diffs` is a usize, so a quoted "5" drops every other setting in the
        // file — including `[[rules.custom]]`.
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("config.toml");
        std::fs::write(
            &path,
            "[retention]\ndiffs = \"5\"\n\n\
             [[rules.custom]]\ncode = \"custom/x\"\n\
             pattern = \"x\"\nmessage = \"m\"\n",
        )
        .unwrap();

        assert!(Config::load(&path).is_err());

        // The same file with an integer parses and keeps the custom rule.
        std::fs::write(
            &path,
            "[retention]\ndiffs = 5\n\n\
             [[rules.custom]]\ncode = \"custom/x\"\n\
             pattern = \"x\"\nmessage = \"m\"\n",
        )
        .unwrap();
        let config = Config::load(&path).unwrap();
        assert_eq!(config.retention.diffs, 5);
        assert!(config.rules.has_custom_rules());
    }

    #[test]
    fn expand_fix_commit_mode_alias_accepts_short_and_full() {
        // Short aliases normalise to the canonical full name.
        assert_eq!(expand_fix_commit_mode_alias("s"), Some("squash"));
        assert_eq!(expand_fix_commit_mode_alias("d"), Some("dirty"));
        assert_eq!(expand_fix_commit_mode_alias("f"), Some("fixup"));
        // Full names are passthrough.
        assert_eq!(expand_fix_commit_mode_alias("squash"), Some("squash"));
        assert_eq!(expand_fix_commit_mode_alias("dirty"), Some("dirty"));
        assert_eq!(expand_fix_commit_mode_alias("fixup"), Some("fixup"));
        // Case-sensitive: uppercase rejected so surprises don't silently
        // parse differently than the documented `s/d/f` + full forms.
        assert_eq!(expand_fix_commit_mode_alias("S"), None);
        assert_eq!(expand_fix_commit_mode_alias("Squash"), None);
        // Other garbage also rejected.
        assert_eq!(expand_fix_commit_mode_alias(""), None);
        assert_eq!(expand_fix_commit_mode_alias("x"), None);
        assert_eq!(expand_fix_commit_mode_alias("commit"), None);
    }

    #[test]
    fn test_config_merge() {
        let mut base = Config {
            max_complexity: Some(20),
            excludes: vec!["*.log".to_string()],
            ..Default::default()
        };

        let override_config = Config {
            max_complexity: Some(15),
            excludes: vec!["*.tmp".to_string()],
            preset: Some("google".to_string()),
            ..Default::default()
        };

        base.merge(override_config);

        assert_eq!(base.max_complexity, Some(15));
        assert_eq!(
            base.excludes,
            vec!["*.log".to_string(), "*.tmp".to_string()]
        );
        assert_eq!(base.preset, Some("google".to_string()));
    }

    #[test]
    fn test_built_in_defaults() {
        let defaults = Config::built_in_defaults();
        assert_eq!(defaults.max_complexity, Some(20));
    }

    #[test]
    fn test_backward_compatibility() {
        // Test that old field names (exclude, plugin) still work via serde aliases
        let toml_with_old_names = r#"
            exclude = ["*.log", "target/**"]

            [plugin]
            sources = [
                { name = "test", enabled = true }
            ]
        "#;

        let config: Config = toml::from_str(toml_with_old_names).unwrap();
        assert_eq!(
            config.excludes,
            vec!["*.log".to_string(), "target/**".to_string()]
        );
        assert!(config.plugins.is_some());
        assert_eq!(config.plugins.as_ref().unwrap().sources.len(), 1);
        assert_eq!(config.plugins.as_ref().unwrap().sources[0].name, "test");
    }

    #[test]
    fn test_new_field_names() {
        // Test that new field names (includes, excludes, plugins) work
        let toml_with_new_names = r#"
            includes = ["src/**", "lib/**"]
            excludes = ["*.log", "target/**"]

            [plugins]
            sources = [
                { name = "test", enabled = true }
            ]
        "#;

        let config: Config = toml::from_str(toml_with_new_names).unwrap();
        assert_eq!(
            config.includes,
            vec!["src/**".to_string(), "lib/**".to_string()]
        );
        assert_eq!(
            config.excludes,
            vec!["*.log".to_string(), "target/**".to_string()]
        );
        assert!(config.plugins.is_some());
        assert_eq!(config.plugins.as_ref().unwrap().sources.len(), 1);
    }

    #[test]
    fn test_language_overrides_simplified_syntax() {
        // Test that simplified language syntax [rust] works (instead of [language_overrides.rust])
        let toml_with_simplified = r#"
            max_complexity = 20

            [rust]
            max_complexity = 15
            excludes = ["target/**"]

            [python]
            max_complexity = 10
            excludes = ["*_test.py"]
        "#;

        let config: Config = toml::from_str(toml_with_simplified).unwrap();
        assert_eq!(config.max_complexity, Some(20));

        // Check Rust overrides
        assert!(config.language_overrides.rust.is_some());
        let rust_config = config.language_overrides.rust.as_ref().unwrap();
        assert_eq!(rust_config.max_complexity, Some(15));
        assert_eq!(rust_config.excludes, vec!["target/**".to_string()]);

        // Check Python overrides
        assert!(config.language_overrides.python.is_some());
        let python_config = config.language_overrides.python.as_ref().unwrap();
        assert_eq!(python_config.max_complexity, Some(10));
        assert_eq!(python_config.excludes, vec!["*_test.py".to_string()]);
    }

    // ==================== LanguageOverrides tests ====================

    #[test]
    fn test_language_overrides_merge() {
        let mut base = LanguageOverrides {
            rust: Some(LanguageConfig {
                max_complexity: Some(15),
                ..Default::default()
            }),
            python: Some(LanguageConfig {
                max_complexity: Some(10),
                ..Default::default()
            }),
            ..Default::default()
        };

        let other = LanguageOverrides {
            rust: Some(LanguageConfig {
                max_complexity: Some(20),
                excludes: vec!["target/**".to_string()],
                ..Default::default()
            }),
            go: Some(LanguageConfig {
                max_complexity: Some(25),
                ..Default::default()
            }),
            ..Default::default()
        };

        base.merge(other);

        // Rust should be overridden
        assert!(base.rust.is_some());
        assert_eq!(base.rust.as_ref().unwrap().max_complexity, Some(20));

        // Python should be preserved (not in other)
        assert!(base.python.is_some());
        assert_eq!(base.python.as_ref().unwrap().max_complexity, Some(10));

        // Go should be added from other
        assert!(base.go.is_some());
        assert_eq!(base.go.as_ref().unwrap().max_complexity, Some(25));
    }

    #[test]
    fn test_language_overrides_merge_none_preserves() {
        let mut base = LanguageOverrides {
            rust: Some(LanguageConfig {
                max_complexity: Some(15),
                ..Default::default()
            }),
            ..Default::default()
        };

        let other = LanguageOverrides::default();
        base.merge(other);

        // Rust should be preserved
        assert!(base.rust.is_some());
        assert_eq!(base.rust.as_ref().unwrap().max_complexity, Some(15));
    }

    // ==================== Config new/default tests ====================

    #[test]
    fn test_config_new() {
        let config = Config::new();
        assert!(config.languages.is_empty());
        assert!(config.includes.is_empty());
        assert!(config.excludes.is_empty());
        assert!(config.max_complexity.is_none());
        assert!(config.preset.is_none());
    }

    #[test]
    fn test_config_default() {
        let config = Config::default();
        assert!(config.languages.is_empty());
        assert!(config.plugins.is_none());
    }

    // ==================== generate_default_toml tests ====================

    #[test]
    fn test_generate_default_toml_is_valid() {
        let toml_content = Config::generate_default_toml();
        // Should be parseable as TOML
        let result: Result<Config, _> = toml::from_str(&toml_content);
        assert!(result.is_ok());
    }

    #[test]
    fn test_generate_default_toml_has_expected_values() {
        let toml_content = Config::generate_default_toml();
        let config: Config = toml::from_str(&toml_content).unwrap();
        assert_eq!(config.max_complexity, Some(20));
        assert!(config.excludes.is_empty());
    }

    // ==================== project_config_path tests ====================

    #[test]
    fn test_project_config_path() {
        let project_dir = Path::new("/home/user/project");
        let config_path = Config::project_config_path(project_dir);
        assert_eq!(
            config_path,
            PathBuf::from("/home/user/project/.linthis/config.toml")
        );
    }

    // ==================== Config merge edge cases ====================

    #[test]
    fn test_config_merge_languages() {
        let mut base = Config {
            languages: ["rust".to_string()].into_iter().collect(),
            ..Default::default()
        };

        let other = Config {
            languages: ["python".to_string(), "go".to_string()]
                .into_iter()
                .collect(),
            ..Default::default()
        };

        base.merge(other);

        // Languages should be replaced, not merged
        assert_eq!(base.languages.len(), 2);
        assert!(base.languages.contains("python"));
        assert!(base.languages.contains("go"));
        assert!(!base.languages.contains("rust"));
    }

    #[test]
    fn test_config_merge_empty_languages_preserves() {
        let mut base = Config {
            languages: ["rust".to_string()].into_iter().collect(),
            ..Default::default()
        };

        let other = Config {
            languages: HashSet::new(),
            ..Default::default()
        };

        base.merge(other);

        // Empty languages should not override
        assert_eq!(base.languages.len(), 1);
        assert!(base.languages.contains("rust"));
    }

    #[test]
    fn test_config_merge_includes_extends() {
        let mut base = Config {
            includes: vec!["src/**".to_string()],
            ..Default::default()
        };

        let other = Config {
            includes: vec!["lib/**".to_string()],
            ..Default::default()
        };

        base.merge(other);

        // Includes should be extended, not replaced
        assert_eq!(
            base.includes,
            vec!["src/**".to_string(), "lib/**".to_string()]
        );
    }

    #[test]
    fn test_config_merge_verbose() {
        let mut base = Config::default();
        let other = Config {
            verbose: Some(true),
            ..Default::default()
        };

        base.merge(other);
        assert_eq!(base.verbose, Some(true));
    }

    // ==================== PluginConfig tests ====================

    #[test]
    fn test_plugin_config_default() {
        let config = PluginConfig::default();
        assert!(config.sources.is_empty());
    }

    #[test]
    fn test_plugin_source_enabled_default() {
        let toml_str = r#"
            [plugins]
            sources = [
                { name = "test" }
            ]
        "#;

        let config: Config = toml::from_str(toml_str).unwrap();
        let sources = &config.plugins.unwrap().sources;
        assert_eq!(sources.len(), 1);
        assert!(sources[0].enabled); // Should default to true
    }

    #[test]
    fn test_plugin_source_with_all_fields() {
        let toml_str = r#"
            [plugins]
            sources = [
                { name = "test", url = "https://example.com/repo.git", ref = "v1.0", enabled = false }
            ]
        "#;

        let config: Config = toml::from_str(toml_str).unwrap();
        let sources = &config.plugins.unwrap().sources;
        assert_eq!(sources[0].name, "test");
        assert_eq!(
            sources[0].url,
            Some("https://example.com/repo.git".to_string())
        );
        assert_eq!(sources[0].git_ref, Some("v1.0".to_string()));
        assert!(!sources[0].enabled);
    }

    // ==================== SourceConfig tests ====================

    #[test]
    fn test_source_config_default() {
        let config = SourceConfig::default();
        assert!(config.test_source.filepath_regex.is_empty());
        assert!(config.auto_generate_source.filepath_regex.is_empty());
        assert!(config.third_party_source.filepath_regex.is_empty());
    }

    #[test]
    fn test_source_config_from_toml() {
        let toml_str = r#"
            [source.test_source]
            filepath_regex = [".*_test\\.py$", "test_.*\\.py$"]

            [source.third_party_source]
            filepath_regex = ["vendor/.*"]
        "#;

        let config: Config = toml::from_str(toml_str).unwrap();
        let source = config.source.unwrap();
        assert_eq!(source.test_source.filepath_regex.len(), 2);
        assert_eq!(source.third_party_source.filepath_regex.len(), 1);
    }

    // ==================== CppLanguageConfig tests ====================

    #[test]
    fn test_cpp_language_config_from_toml() {
        let toml_str = r#"
            [cpp]
            linelength = 120
            cpplint_filter = "-build/c++11,-whitespace/tab"
            max_complexity = 25

            [oc]
            linelength = 150
            cpplint_filter = "-build/header_guard"
        "#;

        let config: Config = toml::from_str(toml_str).unwrap();

        let cpp = config.language_overrides.cpp.unwrap();
        assert_eq!(cpp.linelength, Some(120));
        assert_eq!(
            cpp.cpplint_filter,
            Some("-build/c++11,-whitespace/tab".to_string())
        );
        assert_eq!(cpp.max_complexity, Some(25));

        let oc = config.language_overrides.oc.unwrap();
        assert_eq!(oc.linelength, Some(150));
        assert_eq!(oc.cpplint_filter, Some("-build/header_guard".to_string()));
    }

    #[test]
    fn test_oc_fn_length_from_toml() {
        let toml = r#"
            [oc]
            fn_length = 100
        "#;
        let config: Config = toml::from_str(toml).unwrap();
        let oc = config.language_overrides.oc.unwrap();
        assert_eq!(oc.fn_length, Some(100));
    }

    #[test]
    fn test_cpp_fn_length_from_toml() {
        let toml = r#"
            [cpp]
            fn_length = 50
        "#;
        let config: Config = toml::from_str(toml).unwrap();
        let cpp = config.language_overrides.cpp.unwrap();
        assert_eq!(cpp.fn_length, Some(50));
    }

    #[test]
    fn test_oc_fn_length_default_is_none() {
        let toml = r#"
            [oc]
            linelength = 150
        "#;
        let config: Config = toml::from_str(toml).unwrap();
        let oc = config.language_overrides.oc.unwrap();
        assert_eq!(oc.fn_length, None);
    }

    #[test]
    fn test_objectivec_alias() {
        // Test that 'objectivec' alias works for 'oc'
        let toml_str = r#"
            [objectivec]
            linelength = 200
        "#;

        let config: Config = toml::from_str(toml_str).unwrap();
        let oc = config.language_overrides.oc.unwrap();
        assert_eq!(oc.linelength, Some(200));
    }

    // ==================== get_plugin_sources tests ====================

    #[test]
    fn test_get_plugin_sources_empty() {
        let config = Config::default();
        let sources = config.get_plugin_sources();
        assert!(sources.is_empty());
    }

    #[test]
    fn test_get_plugin_sources_with_plugins() {
        let config = Config {
            plugins: Some(PluginConfig {
                sources: vec![PluginSourceConfig {
                    name: "test".to_string(),
                    url: Some("https://example.com".to_string()),
                    git_ref: Some("main".to_string()),
                    enabled: true,
                }],
            }),
            ..Default::default()
        };

        let sources = config.get_plugin_sources();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].name, "test");
        assert_eq!(sources[0].url, Some("https://example.com".to_string()));
        assert_eq!(sources[0].git_ref, Some("main".to_string()));
        assert!(sources[0].enabled);
    }

    // ==================== fn_length priority chain tests ====================

    /// Helper: create a fake plugin cache dir containing a linthis.toml.
    /// Returns (TempDir, plugin_url) where the URL maps to a subdirectory of the cache.
    fn setup_fake_plugin_cache(linthis_toml_content: &str) -> (tempfile::TempDir, String) {
        let cache_root = tempfile::TempDir::new().unwrap();
        // url_to_cache_path strips scheme and .git suffix:
        // "https://example.com/test-plugin.git" → "{cache_root}/example.com/test-plugin"
        let plugin_dir = cache_root.path().join("example.com").join("test-plugin");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(plugin_dir.join("linthis.toml"), linthis_toml_content).unwrap();
        let url = "https://example.com/test-plugin.git".to_string();
        (cache_root, url)
    }

    /// Helper: create a temp project dir with .linthis/config.toml referencing a plugin.
    fn setup_project_with_plugin(project_toml: &str, plugin_url: &str) -> tempfile::TempDir {
        let project_dir = tempfile::TempDir::new().unwrap();
        let linthis_dir = project_dir.path().join(".linthis");
        std::fs::create_dir_all(&linthis_dir).unwrap();
        let config_content = format!(
            r#"[plugins]
sources = [{{ name = "test-plugin", url = "{}" }}]
{}
"#,
            plugin_url, project_toml
        );
        std::fs::write(linthis_dir.join("config.toml"), config_content).unwrap();
        project_dir
    }

    /// Serialize tests that read or mutate `LINTHIS_TEST_PLUGIN_CACHE_DIR`.
    ///
    /// Cargo runs tests in parallel by default. `Config::load_merged`
    /// reads this env var, so any two tests that race on it can clobber
    /// each other: test A sets `/A/path`, test B sets `/B/path`, test A
    /// calls `load_merged` and sees B's path, asserts on data that
    /// isn't there. Holding this mutex for the full lifetime of the
    /// guard restores test isolation.
    static PLUGIN_CACHE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// RAII guard: lock the test mutex, set `LINTHIS_TEST_PLUGIN_CACHE_DIR`
    /// to `path` (or remove it on `new_unset`), restore the original value
    /// on drop. Even tests that don't *set* the env var should hold a
    /// guard, because they still *read* it via `Config::load_merged` and
    /// could otherwise see a sibling test's value.
    struct PluginCacheEnvGuard {
        _lock: std::sync::MutexGuard<'static, ()>,
        original: Option<String>,
    }

    impl PluginCacheEnvGuard {
        fn new(path: &std::path::Path) -> Self {
            let lock = PLUGIN_CACHE_TEST_LOCK
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            let original = std::env::var("LINTHIS_TEST_PLUGIN_CACHE_DIR").ok();
            std::env::set_var("LINTHIS_TEST_PLUGIN_CACHE_DIR", path);
            Self {
                _lock: lock,
                original,
            }
        }

        /// Acquire the lock and ensure the env var is unset for this test.
        fn new_unset() -> Self {
            let lock = PLUGIN_CACHE_TEST_LOCK
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            let original = std::env::var("LINTHIS_TEST_PLUGIN_CACHE_DIR").ok();
            std::env::remove_var("LINTHIS_TEST_PLUGIN_CACHE_DIR");
            Self {
                _lock: lock,
                original,
            }
        }
    }

    impl Drop for PluginCacheEnvGuard {
        fn drop(&mut self) {
            match &self.original {
                Some(v) => std::env::set_var("LINTHIS_TEST_PLUGIN_CACHE_DIR", v),
                None => std::env::remove_var("LINTHIS_TEST_PLUGIN_CACHE_DIR"),
            }
        }
    }

    #[test]
    fn test_fn_length_plugin_linthis_toml_loaded() {
        // Plugin linthis.toml sets fn_length=60; default is 80.
        // After merging, fn_length should be 60 (plugin overrides built-in default).
        let (cache_root, url) =
            setup_fake_plugin_cache("[cpp]\nfn_length = 60\n[oc]\nfn_length = 60\n");
        let project_dir = setup_project_with_plugin("", &url);

        // Override cache dir so load_plugin_linthis_toml finds our fake plugin.
        // Guard serializes against sibling tests that touch the same env var.
        let _guard = PluginCacheEnvGuard::new(cache_root.path());
        let merged = Config::load_merged(project_dir.path());

        assert_eq!(
            merged
                .language_overrides
                .cpp
                .as_ref()
                .and_then(|c| c.fn_length),
            Some(60)
        );
        assert_eq!(
            merged
                .language_overrides
                .oc
                .as_ref()
                .and_then(|c| c.fn_length),
            Some(60)
        );
    }

    #[test]
    fn test_fn_length_project_config_overrides_plugin() {
        // Plugin sets fn_length=60; project config.toml sets fn_length=40.
        // Project config must win (highest priority).
        let (cache_root, url) =
            setup_fake_plugin_cache("[cpp]\nfn_length = 60\n[oc]\nfn_length = 60\n");
        let project_dir =
            setup_project_with_plugin("\n[cpp]\nfn_length = 40\n[oc]\nfn_length = 40\n", &url);

        let _guard = PluginCacheEnvGuard::new(cache_root.path());
        let merged = Config::load_merged(project_dir.path());

        assert_eq!(
            merged
                .language_overrides
                .cpp
                .as_ref()
                .and_then(|c| c.fn_length),
            Some(40)
        );
        assert_eq!(
            merged
                .language_overrides
                .oc
                .as_ref()
                .and_then(|c| c.fn_length),
            Some(40)
        );
    }

    #[test]
    fn test_fn_length_no_plugin_falls_back_to_none() {
        // No plugin active, no project config override → fn_length is None (checker uses default 80).
        //
        // Isolate from real plugin cache: point LINTHIS_TEST_PLUGIN_CACHE_DIR to
        // an empty temp dir so globally-installed plugins don't leak into the test.
        let empty_cache = tempfile::TempDir::new().unwrap();
        let _guard = PluginCacheEnvGuard::new(empty_cache.path());

        let project_dir = tempfile::TempDir::new().unwrap();
        let merged = Config::load_merged(project_dir.path());

        // No plugin, no config → None (CppChecker::new() will unwrap_or(80))
        assert!(
            merged
                .language_overrides
                .cpp
                .as_ref()
                .and_then(|c| c.fn_length)
                .is_none()
                || merged.language_overrides.cpp.is_none()
        );
    }

    #[test]
    fn test_fn_length_project_config_without_plugin() {
        // Only project config.toml sets fn_length=50; no plugin.
        // Hold the guard with the env var unset so a sibling test that
        // pointed it at a fake cache can't bleed into this read.
        let _guard = PluginCacheEnvGuard::new_unset();

        let project_dir = tempfile::TempDir::new().unwrap();
        let linthis_dir = project_dir.path().join(".linthis");
        std::fs::create_dir_all(&linthis_dir).unwrap();
        std::fs::write(
            linthis_dir.join("config.toml"),
            "[cpp]\nfn_length = 50\n[oc]\nfn_length = 50\n",
        )
        .unwrap();

        let merged = Config::load_merged(project_dir.path());
        assert_eq!(
            merged
                .language_overrides
                .cpp
                .as_ref()
                .and_then(|c| c.fn_length),
            Some(50)
        );
        assert_eq!(
            merged
                .language_overrides
                .oc
                .as_ref()
                .and_then(|c| c.fn_length),
            Some(50)
        );
    }

    #[test]
    fn test_fn_length_merge_order_plugin_then_project() {
        // Directly test Config::merge() priority: project config wins over plugin config.
        let mut plugin_config: Config =
            toml::from_str("[cpp]\nfn_length = 60\n[oc]\nfn_length = 60\n").unwrap();
        let project_config: Config =
            toml::from_str("[cpp]\nfn_length = 30\n[oc]\nfn_length = 30\n").unwrap();
        plugin_config.merge(project_config);
        assert_eq!(
            plugin_config
                .language_overrides
                .cpp
                .as_ref()
                .and_then(|c| c.fn_length),
            Some(30)
        );
        assert_eq!(
            plugin_config
                .language_overrides
                .oc
                .as_ref()
                .and_then(|c| c.fn_length),
            Some(30)
        );
    }
}
