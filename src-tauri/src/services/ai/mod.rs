//! AI Provider System for commit message generation
//!
//! This module provides a flexible, provider-based AI system that supports
//! multiple backends including local (Ollama, LM Studio) and cloud
//! (OpenAI, Anthropic) providers.

pub mod config;
pub mod ledger;
pub mod local;
pub mod mcp;
pub mod mcp_client;
pub mod providers;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::RwLock;

use config::{api_key_account, ConfigLoadError, KeyringSecretStore, SecretStore};
pub use config::{AiConfig, AiTaskRoute, AiTaskTier, ProviderSettings};
pub use ledger::{AiLedger, AiLedgerEntry, AiPrivacySummary, NewAiLedgerEntry};
pub use providers::{
    AnthropicProvider, GeminiProvider, GithubCopilotProvider, LoadedModelMeta,
    LocalInferenceProvider, OllamaProvider, OpenAiCompatibleProvider,
};

use crate::commands::local_ai::SharedLocalAiState;

/// AI provider types supported by the system
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiProviderType {
    Ollama,
    LmStudio,
    OpenAi,
    Anthropic,
    GithubCopilot,
    GoogleGemini,
    LocalInference,
}

impl AiProviderType {
    pub fn display_name(&self) -> &'static str {
        match self {
            AiProviderType::Ollama => "Ollama",
            AiProviderType::LmStudio => "LM Studio",
            AiProviderType::OpenAi => "OpenAI",
            AiProviderType::Anthropic => "Anthropic Claude",
            AiProviderType::GithubCopilot => "GitHub Copilot",
            AiProviderType::GoogleGemini => "Google Gemini",
            AiProviderType::LocalInference => "Local AI (Embedded)",
        }
    }

    pub fn default_endpoint(&self) -> &'static str {
        match self {
            AiProviderType::Ollama => "http://localhost:11434",
            AiProviderType::LmStudio => "http://localhost:1234/v1",
            AiProviderType::OpenAi => "https://api.openai.com/v1",
            AiProviderType::Anthropic => "https://api.anthropic.com",
            AiProviderType::GithubCopilot => "https://api.githubcopilot.com",
            AiProviderType::GoogleGemini => "https://generativelanguage.googleapis.com",
            AiProviderType::LocalInference => "",
        }
    }

    pub fn requires_api_key(&self) -> bool {
        match self {
            AiProviderType::Ollama | AiProviderType::LmStudio | AiProviderType::LocalInference => {
                false
            }
            AiProviderType::OpenAi
            | AiProviderType::Anthropic
            | AiProviderType::GithubCopilot
            | AiProviderType::GoogleGemini => true,
        }
    }

    pub fn default_model(&self) -> &'static str {
        match self {
            AiProviderType::Ollama => "qwen3:4b",
            AiProviderType::LmStudio => "local-model",
            AiProviderType::OpenAi => "gpt-5.4-mini",
            AiProviderType::Anthropic => "claude-haiku-5-5",
            AiProviderType::GithubCopilot => "gpt-6-luna",
            AiProviderType::GoogleGemini => "gemini-3.5-flash-lite",
            AiProviderType::LocalInference => "local",
        }
    }

    pub fn all() -> Vec<AiProviderType> {
        vec![
            AiProviderType::Ollama,
            AiProviderType::LmStudio,
            AiProviderType::OpenAi,
            AiProviderType::Anthropic,
            AiProviderType::GithubCopilot,
            AiProviderType::GoogleGemini,
            AiProviderType::LocalInference,
        ]
    }
}

/// Generated commit message result
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedCommitMessage {
    pub summary: String,
    pub body: Option<String>,
}

/// AI-generated conflict resolution suggestion
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictResolutionSuggestion {
    pub resolved_content: String,
    pub explanation: String,
}

/// Information about an AI provider
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiProviderInfo {
    pub provider_type: AiProviderType,
    pub name: String,
    pub available: bool,
    /// Whether `available` is an answer or a guess.
    ///
    /// Listing the providers must not itself be a network request: for an
    /// OpenAI-compatible cloud provider the reachability probe is an outbound
    /// models-list call, and Settings has to be able to enumerate providers in
    /// order to turn the cloud one OFF. So with offline mode on (or the host
    /// outside the allowlist) the probe is skipped and this is `false`,
    /// meaning "not probed" rather than "unavailable".
    pub probed: bool,
    pub requires_api_key: bool,
    pub has_api_key: bool,
    /// Set when API keys could not be read from or migrated to the OS keyring,
    /// so Settings can explain why a key is missing instead of showing nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_error: Option<String>,
    pub endpoint: String,
    pub models: Vec<String>,
    pub selected_model: Option<String>,
}

/// Why AI is unavailable, for the surfaces that have to explain it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiUnavailable {
    /// Human-readable reason, naming the provider when one is at fault.
    pub reason: String,
    /// True when a provider is chosen in Settings but unreachable, rather than
    /// no provider being configured at all. A surface that hides its AI
    /// affordances when AI was never set up still shows them, disabled, here —
    /// they worked before and the user needs to know why they stopped.
    pub provider_selected: bool,
}

/// Privacy & routing badge metadata for displaying whether an AI feature runs
/// 100% locally or via a cloud provider.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiPrivacyBadgeInfo {
    pub provider_type: AiProviderType,
    pub provider_name: String,
    pub model: String,
    pub is_local: bool,
    pub tier: Option<AiTaskTier>,
}

/// Trait for AI providers
#[async_trait]
pub trait AiProvider: Send + Sync {
    /// Get the provider type
    fn provider_type(&self) -> AiProviderType;

    /// Get the display name
    fn name(&self) -> &str;

    /// Check if the provider is available (e.g., service is running)
    async fn is_available(&self) -> bool;

    /// Actively verify credentials and connectivity when the user clicks Test.
    ///
    /// Defaults to [`is_available`], which already probes local servers and
    /// OpenAI-compatible endpoints. Cloud providers whose `is_available` only
    /// checks local key presence override this to perform a lightweight
    /// authenticated probe.
    async fn verify_connection(&self) -> Result<bool, String> {
        Ok(self.is_available().await)
    }

    /// List available models from the provider
    async fn list_models(&self) -> Result<Vec<String>, String>;

    /// Generate a commit message from a diff
    async fn generate_commit_message(
        &self,
        diff: &str,
        model: Option<&str>,
    ) -> Result<GeneratedCommitMessage, String>;

    /// Generate free-form text from a system prompt and user prompt
    async fn generate_text(
        &self,
        system_prompt: &str,
        user_prompt: &str,
        model: Option<&str>,
        max_tokens: Option<u32>,
    ) -> Result<String, String>;
}

/// The commit message generation prompt
pub const COMMIT_MESSAGE_PROMPT: &str = r#"Generate a concise git commit message for the following diff.
Use conventional commit format: type(scope): description
Types: feat, fix, docs, style, refactor, test, chore

Rules:
- Summary line should be 50 characters or less
- Use imperative mood ("add" not "added")
- Do not end summary with a period
- If the change is simple, just provide the summary
- Only add a body if the change needs explanation

Diff:
"#;

/// Maximum diff size, in BYTES, to send to the AI provider.
pub const MAX_DIFF_BYTES: usize = 12000;

/// Maximum conflict context size, in BYTES, to send to the AI provider.
pub const MAX_CONFLICT_CONTEXT_BYTES: usize = 16000;

/// Maximum commit text size, in BYTES, to send for changelog generation.
pub const MAX_CHANGELOG_BYTES: usize = 24000;

/// Generated changelog result
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedChangelog {
    pub content: String,
}

/// System prompt for AI-powered changelog generation
pub const CHANGELOG_PROMPT: &str = r#"Analyze the following git commits and generate structured release notes in Markdown.

Group changes into these sections (omit empty sections):
## Features
## Bug Fixes
## Performance
## Documentation
## Internal

Rules:
- Write from a user's perspective (what changed for them)
- Use past tense ("Added", "Fixed", "Improved")
- One bullet per logical change (merge related commits into a single bullet)
- Skip merge commits and trivial dependency bumps unless significant
- Include commit short hash in parentheses at end of each bullet, e.g. (abc1234)
- Keep each bullet to one concise sentence
- Do NOT include a title or version header — just the sections

Commits:
"#;

// ========================================================================
// Phase 3: "Local Bouncer" types and prompts
// ========================================================================

/// Risk level for staged changes analysis
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RiskLevel {
    Low,
    Medium,
    High,
}

/// Category of an analysis finding
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FindingCategory {
    Secret,
    Complexity,
    Quality,
}

/// Severity of an analysis finding
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

/// A single finding from staged changes analysis
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisFinding {
    pub category: FindingCategory,
    pub severity: Severity,
    pub message: String,
    pub file_path: Option<String>,
}

/// Result of analyzing staged changes
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedAnalysis {
    pub findings: Vec<AnalysisFinding>,
    pub summary: String,
    pub risk_level: RiskLevel,
    /// Whether the AI half of the check actually ran and parsed.
    ///
    /// `serde(default)`: this same struct is what the MODEL's JSON is parsed
    /// into, and the model does not report on its own liveness. Without the
    /// default a missing field would fail the parse and take the AI pass down
    /// with it — the very failure this field exists to report.
    ///
    /// The regex secret scan always runs; the AI pass can fail (provider
    /// stopped after the availability check, model missing, network down,
    /// unparseable response). Both failures used to be discarded, so a check
    /// that had done nothing but grep for secrets still reported "No issues
    /// found" — false assurance that a review had happened.
    #[serde(default)]
    pub ai_analysis_ran: bool,
    /// Why the AI pass did not run, when it did not.
    #[serde(default)]
    pub ai_error: Option<String>,
}

/// Generated PR description result
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedPrDescription {
    pub body: String,
}

/// A group of files that should be committed together
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitGroup {
    pub label: String,
    pub files: Vec<String>,
    pub suggested_message: String,
}

/// Suggestion for splitting staged changes into multiple commits
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitSplitSuggestion {
    pub should_split: bool,
    pub groups: Vec<CommitGroup>,
    pub explanation: String,
}

/// System prompt for the Commit Composer: regroup a set of changes into a
/// clean series of commits.
pub const RECOMPOSE_PROMPT: &str = r#"You are reorganising a set of code changes into a clean series of git commits. The input lists every changed file and then the diff. Group the files into logically separate commits, ordered so that each commit builds on the previous ones (foundations first, then features that use them, then tests and docs). Return ONLY a JSON object (no markdown fences) with this structure:
{"shouldSplit": true, "groups": [{"label": "short description", "files": ["path1", "path2"], "suggestedMessage": "conventional commit message"}], "explanation": "one sentence on how the changes were grouped"}

Rules:
- Every listed file must appear in exactly one group; use the paths exactly as listed
- Use as few commits as make sense; a single cohesive change is one group
- suggestedMessage: a conventional commit subject line (type(scope): summary), under 72 characters
"#;

/// System prompt for pre-commit "vibe check"
pub const VIBE_CHECK_PROMPT: &str = r#"Analyze the following git diff for potential issues. Return ONLY a JSON object (no markdown fences) with this structure:
{"findings": [{"category": "secret|complexity|quality", "severity": "info|warning|error", "message": "description", "filePath": "path/to/file or null"}], "summary": "one-line summary", "riskLevel": "low|medium|high"}

Check for:
1. **Secrets**: Hardcoded API keys, tokens, passwords, connection strings, private keys
2. **Complexity**: Functions that grew very large, deeply nested logic, high cyclomatic complexity
3. **Quality**: Missing error handling, TODO/FIXME comments added, console.log/println left in

Rules:
- Be concise — one sentence per finding
- Only flag genuine issues, not false positives
- If no issues found, return empty findings array with riskLevel "low"
- filePath should be the file path from the diff header (a/path or b/path)

Diff:
"#;

/// System prompt for PR description generation
pub const PR_DESCRIPTION_PROMPT: &str = r#"Generate a pull request description in Markdown based on the following commits and diff statistics. Return ONLY the markdown body (no JSON wrapper).

Structure:
## Summary
2-3 sentences describing what this PR does and why.

## Changes
- Bulleted list of changes grouped by area (frontend, backend, tests, config)
- One bullet per logical change

## Test Plan
- What should be tested
- Any areas of risk

Rules:
- Focus on "what" and "why", not "how"
- Keep it concise — no more than 15 bullets total
- Use present tense ("Adds", "Fixes", "Updates")

PR Title: {title}

Commits and stats:
"#;

/// System prompt for tangled commit detection
pub const COMMIT_SPLIT_PROMPT: &str = r#"Analyze the following staged diff and determine if it contains multiple logically separate concerns that should be split into separate commits.

Return ONLY a JSON object (no markdown fences):
{"shouldSplit": true|false, "groups": [{"label": "short description", "files": ["path1", "path2"], "suggestedMessage": "conventional commit message"}], "explanation": "why splitting is recommended or why changes are cohesive"}

Rules:
- Only suggest splitting if there are genuinely separate concerns (e.g., a bug fix mixed with a refactor, or a feature addition mixed with test updates for unrelated code)
- Touching multiple files does NOT mean it should be split — related changes across files are normal
- If changes are cohesive, set shouldSplit to false with an empty groups array
- Each group's suggestedMessage should follow conventional commit format (feat:, fix:, refactor:, test:, docs:, chore:)
- File paths should match the paths in the diff headers

Diff:
"#;

/// System prompt for AI-powered conflict resolution
pub const CONFLICT_RESOLUTION_PROMPT: &str = r#"You are a merge conflict resolution assistant. You will be given the "ours" (current branch) and "theirs" (incoming branch) versions of a conflicting code section, optionally with a common ancestor "base" version and surrounding context.

Your task is to produce a single, correct, merged version that:
1. Preserves the intent of both changes when possible
2. Resolves any contradictions intelligently based on code context
3. Maintains correct syntax, indentation, and style consistent with the file

Respond with ONLY a JSON object (no markdown code fences) in this format:
{"resolvedContent": "the merged code here", "explanation": "brief explanation of how you resolved the conflict"}

Do NOT include conflict markers (<<<<<<, =======, >>>>>>>) in the resolved content."#;

// ========================================================================
// Phase 4: "Rebase Pilot" types and prompts
// ========================================================================

/// AI-generated conflict explanation
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictExplanation {
    pub explanation: String,
    pub ours_summary: String,
    pub theirs_summary: String,
}

/// Result of a predictive rebase preview
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RebasePreview {
    pub total_commits: usize,
    pub clean_commits: usize,
    pub conflicting_commits: usize,
    pub conflicts: Vec<PredictedConflict>,
}

/// A predicted conflict from a ghost rebase
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PredictedConflict {
    pub file_path: String,
    pub commit_summary: String,
}

/// Result of matching a natural language query to a reflog entry
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReflogMatch {
    pub index: usize,
    pub description: String,
}

/// System prompt for conflict explanation
pub const CONFLICT_EXPLAIN_PROMPT: &str = r#"You are a git merge conflict analyst. Explain why this conflict occurred in plain language.

Return ONLY a JSON object (no markdown fences):
{"explanation": "plain language explanation of why the conflict exists", "oursSummary": "what the current branch changed", "theirsSummary": "what the incoming branch changed"}

Rules:
- Be concise — 1-2 sentences each
- Focus on the semantic intent, not line-by-line differences
- Use the branch names if provided
- Mention if the changes are compatible (can coexist) or contradictory

"#;

/// System prompt for reflog entry matching
pub const REFLOG_MATCH_PROMPT: &str = r#"Given the following git reflog entries and a user's natural language request, identify which reflog entry best matches their intent.

Return ONLY a JSON object (no markdown fences):
{"index": <reflog_index_number>, "description": "human-readable description of what resetting to this state will do"}

Rules:
- Match the user's intent to the closest reflog entry
- For time-based queries ("10 minutes ago"), match by timestamp
- For action-based queries ("before the rebase"), find the entry just before that action
- For count-based queries ("undo last 3 commits"), count back from HEAD
- The description should explain what will change in plain language

User request: {query}

Reflog:
"#;

/// AI Service managing providers and configuration
pub struct AiService {
    config_dir: PathBuf,
    config: AiConfig,
    /// OS keyring (or a test double) holding provider API keys
    secrets: std::sync::Arc<dyn SecretStore>,
    /// Set when API keys could not be loaded or migrated; saving is refused so
    /// a legacy plaintext key still on disk is not overwritten and lost. The
    /// parsed non-secret settings remain in `config` for the UI.
    secret_error: Option<String>,
    providers: HashMap<AiProviderType, std::sync::Arc<dyn AiProvider>>,
    /// Shared reference to the local inference provider (for loading models)
    local_provider: LocalInferenceProvider,
    /// Shared local AI state for lazy model loading
    local_ai_state: Option<SharedLocalAiState>,
    /// Bounded ring-buffer ledger of AI activity for privacy transparency
    ledger: std::sync::Mutex<AiLedger>,
}

impl AiService {
    /// Create a new AI service
    pub fn new(config_dir: PathBuf) -> Self {
        Self::new_with_store(config_dir, std::sync::Arc::new(KeyringSecretStore))
    }

    /// Create a new AI service with an explicit secret store
    pub fn new_with_store(config_dir: PathBuf, secrets: std::sync::Arc<dyn SecretStore>) -> Self {
        let (config, secret_error) = match AiConfig::load_with(&config_dir, secrets.as_ref()) {
            Ok(config) => (config, None),
            Err(ConfigLoadError::Secret { message, config }) => {
                tracing::error!("AI API keys unavailable: {}", message);
                (*config, Some(message))
            }
            Err(ConfigLoadError::Parse(_)) => (AiConfig::default(), None),
        };

        let mut service = Self {
            config_dir,
            config,
            secrets,
            secret_error,
            providers: HashMap::new(),
            local_provider: LocalInferenceProvider::new(),
            local_ai_state: None,
            ledger: std::sync::Mutex::new(AiLedger::new()),
        };

        // Initialize providers
        service.init_providers();

        service
    }

    /// Initialize all providers
    fn init_providers(&mut self) {
        // Ollama provider
        let ollama_settings = self
            .config
            .providers
            .get(&AiProviderType::Ollama)
            .cloned()
            .unwrap_or_default();
        let ollama = OllamaProvider::new(
            ollama_settings
                .endpoint
                .unwrap_or_else(|| AiProviderType::Ollama.default_endpoint().to_string()),
        );
        self.providers
            .insert(AiProviderType::Ollama, std::sync::Arc::new(ollama));

        // LM Studio provider (OpenAI compatible)
        let lm_settings = self
            .config
            .providers
            .get(&AiProviderType::LmStudio)
            .cloned()
            .unwrap_or_default();
        let lm_studio = OpenAiCompatibleProvider::new(
            AiProviderType::LmStudio,
            "LM Studio".to_string(),
            lm_settings
                .endpoint
                .unwrap_or_else(|| AiProviderType::LmStudio.default_endpoint().to_string()),
            None, // No API key for local
        );
        self.providers
            .insert(AiProviderType::LmStudio, std::sync::Arc::new(lm_studio));

        // OpenAI provider
        let openai_settings = self
            .config
            .providers
            .get(&AiProviderType::OpenAi)
            .cloned()
            .unwrap_or_default();
        let openai = OpenAiCompatibleProvider::new(
            AiProviderType::OpenAi,
            "OpenAI".to_string(),
            openai_settings
                .endpoint
                .unwrap_or_else(|| AiProviderType::OpenAi.default_endpoint().to_string()),
            openai_settings.api_key,
        );
        self.providers
            .insert(AiProviderType::OpenAi, std::sync::Arc::new(openai));

        // Anthropic provider
        let anthropic_settings = self
            .config
            .providers
            .get(&AiProviderType::Anthropic)
            .cloned()
            .unwrap_or_default();
        let anthropic = AnthropicProvider::new(
            anthropic_settings
                .endpoint
                .unwrap_or_else(|| AiProviderType::Anthropic.default_endpoint().to_string()),
            anthropic_settings.api_key,
        );
        self.providers
            .insert(AiProviderType::Anthropic, std::sync::Arc::new(anthropic));

        // GitHub Copilot provider
        let copilot_settings = self
            .config
            .providers
            .get(&AiProviderType::GithubCopilot)
            .cloned()
            .unwrap_or_default();
        let copilot = GithubCopilotProvider::new(
            copilot_settings
                .endpoint
                .unwrap_or_else(|| AiProviderType::GithubCopilot.default_endpoint().to_string()),
            copilot_settings.api_key,
        );
        self.providers
            .insert(AiProviderType::GithubCopilot, std::sync::Arc::new(copilot));

        // Google Gemini provider
        let gemini_settings = self
            .config
            .providers
            .get(&AiProviderType::GoogleGemini)
            .cloned()
            .unwrap_or_default();
        let gemini = GeminiProvider::new(
            gemini_settings
                .endpoint
                .unwrap_or_else(|| AiProviderType::GoogleGemini.default_endpoint().to_string()),
            gemini_settings.api_key,
        );
        self.providers
            .insert(AiProviderType::GoogleGemini, std::sync::Arc::new(gemini));

        // Local inference provider — reuse shared instance to preserve loaded engine
        self.providers.insert(
            AiProviderType::LocalInference,
            std::sync::Arc::new(self.local_provider.clone()),
        );
    }

    /// Get the local model status
    pub async fn get_local_model_status(&self) -> providers::LocalModelStatus {
        self.local_provider.get_status().await
    }

    /// Get the display name of the currently loaded local model, if any.
    pub async fn get_loaded_model_name(&self) -> Option<String> {
        self.local_provider.get_model_name().await
    }

    /// Get the current configuration
    pub fn get_config(&self) -> &AiConfig {
        &self.config
    }

    /// The endpoint a provider would be contacted on.
    pub fn endpoint_for(&self, provider_type: AiProviderType) -> String {
        self.config
            .providers
            .get(&provider_type)
            .and_then(|s| s.endpoint.clone())
            .unwrap_or_else(|| provider_type.default_endpoint().to_string())
    }

    /// Whether a request to `provider_type` is permitted by the security
    /// settings. A provider on loopback (Ollama, LM Studio) or with no endpoint
    /// at all (the embedded model) never leaves the machine and stays usable
    /// with offline mode on — that is the whole point of running one.
    pub fn provider_network_allowed(&self, provider_type: AiProviderType) -> bool {
        let endpoint = self.endpoint_for(provider_type);
        if !crate::services::security::endpoint_allowed(&endpoint) {
            return false;
        }
        if provider_type == AiProviderType::GithubCopilot
            && providers::github_copilot::uses_github_token_exchange(&endpoint)
        {
            return crate::services::security::endpoint_allowed(
                providers::github_copilot::COPILOT_TOKEN_EXCHANGE_URL,
            );
        }
        true
    }

    /// Guard every outbound endpoint required for `provider_type` at `endpoint`.
    pub(crate) fn guard_provider_endpoints(
        provider_type: AiProviderType,
        endpoint: &str,
    ) -> crate::error::Result<()> {
        crate::services::security::guard_endpoint(endpoint)?;
        if provider_type == AiProviderType::GithubCopilot
            && providers::github_copilot::uses_github_token_exchange(endpoint)
        {
            crate::services::security::guard_endpoint(
                providers::github_copilot::COPILOT_TOKEN_EXCHANGE_URL,
            )?;
        }
        Ok(())
    }

    /// Guard every outbound endpoint required for the provider serving `tier`
    /// (explicit task route if set, else the active provider).
    pub fn guard_tier_network(&self, tier: AiTaskTier) -> crate::error::Result<()> {
        let provider_type = self
            .config
            .task_routes
            .get(&tier)
            .map(|r| r.provider)
            .or(self.config.active_provider);
        if let Some(pt) = provider_type {
            let endpoint = self.endpoint_for(pt);
            Self::guard_provider_endpoints(pt, &endpoint)?;
        }
        Ok(())
    }

    /// Return the specific endpoint that security settings are blocking for `provider_type`.
    fn blocked_endpoint_for(&self, provider_type: AiProviderType) -> String {
        let endpoint = self.endpoint_for(provider_type);
        if !crate::services::security::endpoint_allowed(&endpoint) {
            return endpoint;
        }
        if provider_type == AiProviderType::GithubCopilot
            && providers::github_copilot::uses_github_token_exchange(&endpoint)
        {
            return providers::github_copilot::COPILOT_TOKEN_EXCHANGE_URL.to_string();
        }
        endpoint
    }

    /// The endpoint of the provider chosen in Settings, or `None` when nothing
    /// is chosen and a request would fall back to whatever is reachable.
    pub fn active_provider_endpoint(&self) -> Option<String> {
        self.config.active_provider.map(|pt| self.endpoint_for(pt))
    }

    /// True if `provider_type` executes on this machine (`LocalInference`, or
    /// `Ollama`/`LmStudio` configured on a loopback address).
    pub fn is_local_provider(&self, provider_type: AiProviderType) -> bool {
        match provider_type {
            AiProviderType::LocalInference => true,
            AiProviderType::Ollama | AiProviderType::LmStudio => {
                let ep = self.endpoint_for(provider_type).to_ascii_lowercase();
                ep.is_empty()
                    || ep.starts_with("http://localhost")
                    || ep.starts_with("http://127.0.0.1")
                    || ep.starts_with("http://[::1]")
                    || ep.starts_with("https://localhost")
                    || ep.starts_with("https://127.0.0.1")
                    || ep.starts_with("https://[::1]")
            }
            _ => false,
        }
    }

    /// Get per-task routing overrides.
    pub fn get_task_routes(&self) -> HashMap<AiTaskTier, AiTaskRoute> {
        self.config.task_routes.clone()
    }

    /// Set or clear a per-task routing override for `tier`.
    pub fn set_task_route(
        &mut self,
        tier: AiTaskTier,
        route: Option<AiTaskRoute>,
    ) -> Result<(), String> {
        let mut candidate = self.config.clone();
        match route {
            Some(r) => {
                candidate.task_routes.insert(tier, r);
            }
            None => {
                candidate.task_routes.remove(&tier);
            }
        }
        self.persist_config(&candidate)?;
        self.config = candidate;
        Ok(())
    }

    /// Return all recorded AI activity ledger entries (newest first).
    pub fn get_ledger(&self) -> Vec<AiLedgerEntry> {
        self.ledger.lock().unwrap_or_else(|e| e.into_inner()).list()
    }

    /// Clear the AI activity ledger.
    pub fn clear_ledger(&self) {
        self.ledger
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Return aggregated local vs cloud call & token statistics.
    pub fn get_privacy_summary(&self) -> AiPrivacySummary {
        self.ledger
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .summary()
    }

    /// Append a new entry to the AI activity ledger.
    pub fn record_ledger_entry(&self, entry: NewAiLedgerEntry) -> AiLedgerEntry {
        self.ledger
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record(entry)
    }

    /// Get information about all providers
    pub async fn get_providers_info(&self) -> Vec<AiProviderInfo> {
        let mut infos = Vec::new();

        for provider_type in AiProviderType::all() {
            if let Some(provider) = self.providers.get(&provider_type) {
                let settings = self.config.providers.get(&provider_type);
                // Probing is itself a network request for a cloud provider, and
                // this list is what Settings renders — including the switch the
                // user needs in order to turn that provider off. So when the
                // security settings forbid reaching it, report it unprobed
                // instead of reaching out or hiding it.
                let probed = self.provider_network_allowed(provider_type);
                let (available, models) = if probed {
                    (
                        provider.is_available().await,
                        provider.list_models().await.unwrap_or_default(),
                    )
                } else {
                    (false, Vec::new())
                };

                infos.push(AiProviderInfo {
                    provider_type,
                    name: provider.name().to_string(),
                    available,
                    probed,
                    requires_api_key: provider_type.requires_api_key(),
                    has_api_key: settings.and_then(|s| s.api_key.as_ref()).is_some(),
                    key_error: if provider_type.requires_api_key() {
                        self.secret_error
                            .clone()
                            .or_else(|| self.config.key_errors.get(&provider_type).cloned())
                    } else {
                        None
                    },
                    endpoint: settings
                        .and_then(|s| s.endpoint.clone())
                        .unwrap_or_else(|| provider_type.default_endpoint().to_string()),
                    models,
                    selected_model: settings.and_then(|s| s.model.clone()),
                });
            }
        }

        infos
    }

    /// Set the active provider
    pub fn set_active_provider(&mut self, provider_type: AiProviderType) -> Result<(), String> {
        let mut candidate = self.config.clone();
        candidate.active_provider = Some(provider_type);
        self.persist_config(&candidate)?;
        self.config = candidate;
        Ok(())
    }

    /// Set API key for a provider
    pub fn set_api_key(
        &mut self,
        provider_type: AiProviderType,
        api_key: Option<String>,
    ) -> Result<(), String> {
        self.ensure_config_save_allowed()?;

        // An empty key means "clear"; an empty keychain item reads back as an error.
        let api_key = api_key.filter(|k| !k.trim().is_empty());
        let has_key = api_key.is_some();

        // Build and persist config candidate before committing live state,
        // keeping the keyring write first so keyring failures touch nothing.
        let mut candidate = self.config.clone();
        candidate.key_errors.remove(&provider_type);
        let settings = candidate.providers.entry(provider_type).or_default();
        settings.api_key = api_key.clone();

        // Auto-select this provider if none is active and a key was provided
        if has_key && candidate.active_provider.is_none() {
            candidate.active_provider = Some(provider_type);
        }

        // Capture prior keyring state so a config persistence failure rolls back
        // the keyring mutation cleanly instead of leaving keyring/config split-brain.
        let prev_key = self
            .config
            .providers
            .get(&provider_type)
            .and_then(|s| s.api_key.clone());

        // Keyring first: if it fails, nothing changes and the error is surfaced.
        let account = api_key_account(provider_type);
        match &api_key {
            Some(key) => self.secrets.set(&account, key),
            None => self.secrets.delete(&account),
        }
        .map_err(|e| format!("Failed to update the API key in the OS keyring: {}", e))?;

        if let Err(err) = self.persist_config(&candidate) {
            let rollback = match &prev_key {
                Some(old) => self.secrets.set(&account, old),
                None if api_key.is_some() => self.secrets.delete(&account),
                None => Ok(()),
            };
            if let Err(rb_err) = rollback {
                return Err(format!(
                    "{}; additionally failed to roll back OS keyring: {}",
                    err, rb_err
                ));
            }
            return Err(err);
        }
        self.config = candidate;
        // Reinitialize providers to pick up new key
        self.init_providers();
        Ok(())
    }

    /// Set the model for a provider
    pub fn set_model(
        &mut self,
        provider_type: AiProviderType,
        model: Option<String>,
    ) -> Result<(), String> {
        let mut candidate = self.config.clone();
        candidate.providers.entry(provider_type).or_default().model = model;
        self.persist_config(&candidate)?;
        self.config = candidate;
        Ok(())
    }

    /// Set custom endpoint for a provider
    pub fn set_endpoint(
        &mut self,
        provider_type: AiProviderType,
        endpoint: Option<String>,
    ) -> Result<(), String> {
        let mut candidate = self.config.clone();
        candidate
            .providers
            .entry(provider_type)
            .or_default()
            .endpoint = endpoint;
        self.persist_config(&candidate)?;
        self.config = candidate;
        // Reinitialize providers to use new endpoint
        self.init_providers();
        Ok(())
    }

    /// Set the shared local AI state reference for lazy model loading.
    /// Must be called after both AiState and SharedLocalAiState are created.
    pub fn set_local_ai_state(&mut self, state: SharedLocalAiState) {
        self.local_ai_state = Some(state);
    }

    /// Lazily load a local GGUF model if one is downloaded but not yet loaded.
    ///
    /// This defers model loading to avoid startup race conditions:
    /// instead of loading the model at startup (which could race with other
    /// initialization), we defer loading until the first inference request.
    pub async fn ensure_local_model_loaded(&self) -> Result<(), String> {
        // Already loaded or loading — nothing to do
        let status = self.local_provider.get_status().await;
        if status == providers::LocalModelStatus::Ready
            || status == providers::LocalModelStatus::Loading
        {
            return Ok(());
        }

        let local_state = match &self.local_ai_state {
            Some(s) => s.clone(),
            None => return Err("Local AI state not available".to_string()),
        };

        let local = local_state.read().await;
        let downloaded = local.model_manager.list_downloaded().unwrap_or_default();

        // Pick the first model whose GGUF file is actually on disk and look up
        // its registry entry. A directory left with only its metadata cannot be
        // loaded, and trying would leave the provider stuck in the error state.
        let model = match downloaded
            .iter()
            .find(|m| m.status == local::model_manager::ModelStatus::Downloaded)
        {
            Some(m) => m,
            None => return Ok(()), // Nothing loadable — nothing to do
        };
        let meta = local
            .registry
            .get_by_id(&model.id)
            .map(|entry| providers::LoadedModelMeta {
                tier: entry.tier,
                architecture: entry.architecture.clone(),
                context_length: entry.context_length,
            })
            .or_else(|| {
                local.model_manager.get_downloaded_meta(&model.id).map(
                    |(_display_name, architecture, context_length)| providers::LoadedModelMeta {
                        tier: local::ModelTier::Standard,
                        architecture,
                        context_length,
                    },
                )
            });
        let model_path = model.path.clone();
        let display_name = model.display_name.clone();
        drop(local);

        tracing::info!("Lazy-loading local model: {}", display_name);
        match self.load_local_model(&model_path, display_name, meta).await {
            Ok(()) => Ok(()),
            Err(_)
                if matches!(
                    self.local_provider.get_status().await,
                    providers::LocalModelStatus::Loading | providers::LocalModelStatus::Ready
                ) =>
            {
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// True if a downloaded local model is waiting to be lazy-loaded.
    ///
    /// The GGUF file must be present: a model directory left with only its
    /// metadata is not loadable, so it does not count. `list_downloaded` also
    /// ignores in-flight downloads, whose metadata is written last.
    pub async fn has_loadable_local_model(&self) -> bool {
        let local_state = match &self.local_ai_state {
            Some(s) => s,
            None => return false,
        };
        let local = local_state.read().await;
        local
            .model_manager
            .list_downloaded()
            .unwrap_or_default()
            .iter()
            .any(|m| m.status == local::model_manager::ModelStatus::Downloaded)
    }

    async fn loadable_local_model_name(&self) -> Option<String> {
        if let Some(loaded) = self.get_loaded_model_name().await {
            return Some(loaded);
        }
        let local_state = self.local_ai_state.as_ref()?;
        let local = local_state.read().await;
        local
            .model_manager
            .list_downloaded()
            .unwrap_or_default()
            .into_iter()
            .find(|m| m.status == local::model_manager::ModelStatus::Downloaded)
            .map(|m| m.display_name)
    }

    /// True when local inference is the provider a request would be served by:
    /// it is the choice made in Settings, or nothing has been chosen and the
    /// scan below tries local inference first.
    fn local_inference_would_serve(&self) -> bool {
        matches!(
            self.config.active_provider,
            None | Some(AiProviderType::LocalInference)
        )
    }

    /// Why an AI request would fail right now, or `None` if it would succeed.
    ///
    /// A downloaded-but-unloaded local model counts as available: the model is
    /// only ever loaded on demand (see [`AiService::ensure_local_model_loaded`]),
    /// never at startup, so reporting it as unavailable would hide AI features
    /// that do in fact work after every restart. That only holds when local
    /// inference is the provider a request would actually use — a provider
    /// chosen in Settings is never substituted, so a downloaded model does not
    /// make some other unavailable choice work.
    pub async fn unavailable_reason(&self) -> Option<String> {
        if self.local_inference_would_serve()
            && self.provider_network_allowed(AiProviderType::LocalInference)
            && self.has_loadable_local_model().await
        {
            return None;
        }
        self.resolve_provider_inner(false).await.err()
    }

    /// Whether an AI request would succeed right now.
    pub async fn has_available_provider(&self) -> bool {
        self.unavailable_reason().await.is_none()
    }

    /// Why an AI request for `tier` would fail right now, or `None` if it would succeed.
    ///
    /// Respects any explicit `task_routes` override for `tier` without probing or
    /// loading the unrelated global `active_provider`. Availability checks never
    /// lazily load a local GGUF model (reserving loading for actual inference so
    /// explicit Unload stays unloaded).
    pub async fn unavailable_reason_for_tier(&self, tier: AiTaskTier) -> Option<String> {
        if let Some(route) = self.config.task_routes.get(&tier) {
            if route.provider == AiProviderType::LocalInference
                && self.provider_network_allowed(AiProviderType::LocalInference)
                && self.has_loadable_local_model().await
            {
                return None;
            }
            return self
                .resolve_provider_for_tier_inner(tier, false)
                .await
                .err();
        }
        self.unavailable_reason().await
    }

    /// Whether an AI request for `tier` would succeed right now.
    pub async fn has_available_provider_for_tier(&self, tier: AiTaskTier) -> bool {
        self.unavailable_reason_for_tier(tier).await.is_none()
    }

    /// Whether a provider has been explicitly chosen for `tier` (either via a
    /// per-task route or via the global active provider).
    pub fn has_provider_selected_for_tier(&self, tier: AiTaskTier) -> bool {
        self.config.task_routes.contains_key(&tier) || self.config.active_provider.is_some()
    }

    /// Clone a handle to a registered provider so callers can run slow network
    /// probes (like `verify_connection`) without holding the `AiState` lock.
    pub fn provider_handle(
        &self,
        provider_type: AiProviderType,
    ) -> Result<std::sync::Arc<dyn AiProvider>, String> {
        self.providers
            .get(&provider_type)
            .cloned()
            .ok_or_else(|| format!("Provider {:?} not found", provider_type))
    }

    /// Resolve the provider that will serve a request, loading the local model
    /// only when it is the model that will actually answer.
    ///
    /// A choice made in Settings is honoured exactly: when the chosen provider
    /// is unavailable the request fails naming it instead of quietly going
    /// somewhere else, so a diff never reaches a provider the user did not
    /// pick — and a downloaded-but-unloaded local model is never loaded on
    /// behalf of a *different* chosen provider that happens to be down.
    /// Loading a GGUF costs gigabytes of RAM/GPU, so the load is only
    /// attempted when local inference is the provider that could actually
    /// serve: it is the explicit choice, or nothing has been chosen and the
    /// scan below tries local inference first. The scan across every other
    /// provider applies only when nothing has been chosen.
    pub async fn resolve_provider(&self) -> Result<(&dyn AiProvider, AiProviderType), String> {
        self.resolve_provider_inner(true).await
    }

    async fn resolve_provider_inner(
        &self,
        lazy_load_local: bool,
    ) -> Result<(&dyn AiProvider, AiProviderType), String> {
        if let Some(pt) = self.config.active_provider {
            if lazy_load_local && pt == AiProviderType::LocalInference {
                // Deferred from startup to avoid races; loaded here since the
                // user chose this provider explicitly.
                if let Err(e) = self.ensure_local_model_loaded().await {
                    tracing::debug!("Lazy model load skipped: {}", e);
                }
            }

            // A provider the security settings forbid reaching is not probed
            // and not used, whatever its state.
            if self.provider_network_allowed(pt) {
                if let Some(provider) = self.providers.get(&pt) {
                    if provider.is_available().await {
                        return Ok((provider.as_ref(), pt));
                    }
                }
            } else {
                return Err(format!(
                    "{} is at {}, which your security settings do not allow reaching. \
                     Turn off offline mode or allowlist its host in Settings > Security, \
                     or select a local provider.",
                    pt.display_name(),
                    self.blocked_endpoint_for(pt)
                ));
            }

            let hint = match pt {
                AiProviderType::LocalInference => {
                    "Please download and load a model in Settings > Local AI, or select a different provider."
                }
                _ if pt.requires_api_key() => {
                    "Please check its API key in Settings, or select a different provider."
                }
                _ => "Please make sure it is running, or select a different provider in Settings.",
            };
            return Err(format!("{} is not available. {}", pt.display_name(), hint));
        }

        // Nothing chosen — use whatever is reachable. Local inference ranks
        // above every other fallback, so it gets first refusal: load it now,
        // deferred from startup to avoid races.
        if lazy_load_local {
            if let Err(e) = self.ensure_local_model_loaded().await {
                tracing::debug!("Lazy model load skipped: {}", e);
            }
        }
        if let Some(provider) = self.providers.get(&AiProviderType::LocalInference) {
            if provider.is_available().await {
                return Ok((provider.as_ref(), AiProviderType::LocalInference));
            }
        }

        // Fall back to any other available provider, in a deterministic order.
        // Iterating `self.providers` (a HashMap) directly would pick an
        // unpredictable provider across runs when several have keys configured.
        for pt in AiProviderType::all() {
            if pt == AiProviderType::LocalInference {
                continue; // Already checked above
            }
            // Skipped rather than probed: the scan runs on every availability
            // check, so probing a forbidden host here would leak a request per
            // check even with offline mode on.
            if !self.provider_network_allowed(pt) {
                continue;
            }
            if let Some(provider) = self.providers.get(&pt) {
                if provider.is_available().await {
                    return Ok((provider.as_ref(), pt));
                }
            }
        }

        Err("No AI provider available. Please configure a provider in Settings.".to_string())
    }

    /// Find the provider that will serve a request, if any.
    ///
    /// Thin wrapper over [`AiService::resolve_provider`] for callers that only
    /// need to know whether AI is usable: availability has to answer for the
    /// same provider a request would actually use.
    pub async fn find_available_provider(&self) -> Option<(&dyn AiProvider, AiProviderType)> {
        self.resolve_provider().await.ok()
    }

    /// Resolve the provider and model for a specific [`AiTaskTier`].
    ///
    /// When `config.task_routes` explicitly configures a provider for `tier`,
    /// that route is authoritative and never silently substitutes a different
    /// provider (preventing e.g. a local-only task route from leaking diffs to
    /// a cloud default provider). When no override exists for `tier`, delegates
    /// to [`AiService::resolve_provider`].
    pub async fn resolve_provider_for_tier(
        &self,
        tier: AiTaskTier,
    ) -> Result<(&dyn AiProvider, AiProviderType, Option<String>), String> {
        self.resolve_provider_for_tier_inner(tier, true).await
    }

    async fn resolve_provider_for_tier_inner(
        &self,
        tier: AiTaskTier,
        lazy_load_local: bool,
    ) -> Result<(&dyn AiProvider, AiProviderType, Option<String>), String> {
        if let Some(route) = self.config.task_routes.get(&tier) {
            let pt = route.provider;
            if lazy_load_local && pt == AiProviderType::LocalInference {
                if let Err(e) = self.ensure_local_model_loaded().await {
                    tracing::debug!("Lazy model load for tier {:?} skipped: {}", tier, e);
                }
            }
            if !self.provider_network_allowed(pt) {
                return Err(format!(
                    "{} is at {}, which your security settings do not allow reaching. \
                     Turn off offline mode or allowlist its host in Settings > Security, \
                     or change the task route in Settings.",
                    pt.display_name(),
                    self.blocked_endpoint_for(pt)
                ));
            }
            if let Some(provider) = self.providers.get(&pt) {
                if provider.is_available().await {
                    let model = route
                        .model
                        .clone()
                        .filter(|m| !m.trim().is_empty())
                        .or_else(|| self.config.providers.get(&pt).and_then(|s| s.model.clone()));
                    return Ok((provider.as_ref(), pt, model));
                }
            }

            let hint = match pt {
                AiProviderType::LocalInference => {
                    "Please download and load a model in Settings > Local AI, or change this task route in Settings."
                }
                _ if pt.requires_api_key() => {
                    "Please check its API key in Settings, or change this task route in Settings."
                }
                _ => {
                    "Please make sure it is running, or change this task route in Settings."
                }
            };
            return Err(format!(
                "{} (routed for this task) is not available. {}",
                pt.display_name(),
                hint
            ));
        }

        let (provider, pt) = self.resolve_provider_inner(lazy_load_local).await?;
        let model = self.config.providers.get(&pt).and_then(|s| s.model.clone());
        Ok((provider, pt, model))
    }

    async fn resolve_ledger_model_name(
        &self,
        provider_type: AiProviderType,
        model_override: Option<&str>,
    ) -> String {
        if provider_type == AiProviderType::LocalInference {
            return self
                .get_loaded_model_name()
                .await
                .unwrap_or_else(|| provider_type.default_model().to_string());
        }
        model_override
            .map(str::to_string)
            .unwrap_or_else(|| provider_type.default_model().to_string())
    }

    /// Execute `op` while preventing concurrent local-model loads from starting,
    /// returning an error if a local model load is currently in progress.
    pub async fn run_while_local_model_not_loading<T, F>(&self, op: F) -> Result<T, String>
    where
        F: FnOnce() -> Result<T, String>,
    {
        self.local_provider.run_while_not_loading(op).await
    }

    /// Endpoint that a request for `tier` will target, preferring any explicit
    /// per-task route over the global `active_provider`.
    pub fn endpoint_for_tier(&self, tier: AiTaskTier) -> Option<String> {
        if let Some(route) = self.config.task_routes.get(&tier) {
            return Some(self.endpoint_for(route.provider));
        }
        self.active_provider_endpoint()
    }

    /// Return privacy & routing badge information for the active route (or for
    /// a specific task tier if `tier` is provided).
    pub async fn active_route_info(&self, tier: Option<AiTaskTier>) -> Option<AiPrivacyBadgeInfo> {
        if let Some(t) = tier {
            if let Some(route) = self.config.task_routes.get(&t) {
                if route.provider == AiProviderType::LocalInference {
                    if !self.provider_network_allowed(AiProviderType::LocalInference) {
                        return None;
                    }
                    let model = self.loadable_local_model_name().await?;
                    return Some(AiPrivacyBadgeInfo {
                        provider_type: AiProviderType::LocalInference,
                        provider_name: AiProviderType::LocalInference.display_name().to_string(),
                        model,
                        is_local: true,
                        tier,
                    });
                }
                let (_provider, pt, model_opt) =
                    self.resolve_provider_for_tier_inner(t, false).await.ok()?;
                let model = self
                    .resolve_ledger_model_name(pt, model_opt.as_deref())
                    .await;
                return Some(AiPrivacyBadgeInfo {
                    provider_type: pt,
                    provider_name: pt.display_name().to_string(),
                    model,
                    is_local: self.is_local_provider(pt),
                    tier,
                });
            }
        }

        if self.local_inference_would_serve()
            && self.provider_network_allowed(AiProviderType::LocalInference)
        {
            if let Some(model) = self.loadable_local_model_name().await {
                return Some(AiPrivacyBadgeInfo {
                    provider_type: AiProviderType::LocalInference,
                    provider_name: AiProviderType::LocalInference.display_name().to_string(),
                    model,
                    is_local: true,
                    tier,
                });
            }
        }

        let (_provider, pt) = self.resolve_provider_inner(false).await.ok()?;
        let model_opt = self.config.providers.get(&pt).and_then(|s| s.model.clone());
        let model = self
            .resolve_ledger_model_name(pt, model_opt.as_deref())
            .await;

        Some(AiPrivacyBadgeInfo {
            provider_type: pt,
            provider_name: pt.display_name().to_string(),
            model,
            is_local: self.is_local_provider(pt),
            tier,
        })
    }

    /// Save a candidate configuration to disk without mutating live state on error
    fn persist_config(&self, config: &AiConfig) -> Result<(), String> {
        self.ensure_config_save_allowed()?;
        config.save(&self.config_dir)
    }

    fn ensure_config_save_allowed(&self) -> Result<(), String> {
        if let Some(msg) = &self.secret_error {
            return Err(msg.clone());
        }
        Ok(())
    }

    /// Test if a provider is available and its credentials are valid
    pub async fn test_provider(&self, provider_type: AiProviderType) -> Result<bool, String> {
        let provider = self
            .providers
            .get(&provider_type)
            .ok_or_else(|| format!("Provider {:?} not found", provider_type))?;

        provider.verify_connection().await
    }

    /// Generate a commit message using the active (or `FastText` tier) provider
    pub async fn generate_commit_message(
        &self,
        diff: String,
    ) -> Result<GeneratedCommitMessage, String> {
        let (provider, provider_type, model_override) =
            self.resolve_provider_for_tier(AiTaskTier::FastText).await?;

        // Truncate diff if too long (skip for local inference — it handles
        // per-file truncation internally and needs all files for good summaries)
        let truncated_diff = if provider_type == AiProviderType::LocalInference {
            diff
        } else if diff.len() > MAX_DIFF_BYTES {
            format!(
                "{}...\n[Diff truncated for length]",
                truncate_at_char_boundary(&diff, MAX_DIFF_BYTES)
            )
        } else {
            diff
        };

        let model_name = self
            .resolve_ledger_model_name(provider_type, model_override.as_deref())
            .await;
        let is_local = self.is_local_provider(provider_type);
        let prompt_bytes = COMMIT_MESSAGE_PROMPT.len() + truncated_diff.len();
        let start = std::time::Instant::now();

        let result = provider
            .generate_commit_message(&truncated_diff, model_override.as_deref())
            .await;

        let duration_ms = start.elapsed().as_millis() as u64;
        match &result {
            Ok(msg) => {
                let response_bytes =
                    msg.summary.len() + msg.body.as_ref().map(|b| b.len()).unwrap_or(0);
                self.record_ledger_entry(NewAiLedgerEntry {
                    feature: "commit_message".to_string(),
                    task_tier: AiTaskTier::FastText,
                    provider_type,
                    model: model_name,
                    is_local,
                    prompt_bytes,
                    response_bytes,
                    duration_ms,
                    success: true,
                    error_message: None,
                    prompt: truncated_diff,
                });
            }
            Err(err) => {
                self.record_ledger_entry(NewAiLedgerEntry {
                    feature: "commit_message".to_string(),
                    task_tier: AiTaskTier::FastText,
                    provider_type,
                    model: model_name,
                    is_local,
                    prompt_bytes,
                    response_bytes: 0,
                    duration_ms,
                    success: false,
                    error_message: Some(err.clone()),
                    prompt: truncated_diff,
                });
            }
        }

        result
    }

    /// Generate free-form text for a specific feature and [`AiTaskTier`],
    /// recording the execution in the AI Privacy & Activity Ledger.
    pub async fn generate_text_for_feature(
        &self,
        feature: &str,
        tier: AiTaskTier,
        system_prompt: &str,
        user_prompt: &str,
        max_tokens: Option<u32>,
    ) -> Result<String, String> {
        let (provider, provider_type, model_override) =
            self.resolve_provider_for_tier(tier).await?;

        let model_name = self
            .resolve_ledger_model_name(provider_type, model_override.as_deref())
            .await;
        let is_local = self.is_local_provider(provider_type);
        let prompt_bytes = system_prompt.len() + user_prompt.len();
        let start = std::time::Instant::now();

        let result = provider
            .generate_text(
                system_prompt,
                user_prompt,
                model_override.as_deref(),
                max_tokens,
            )
            .await;

        let duration_ms = start.elapsed().as_millis() as u64;
        match &result {
            Ok(response) => {
                self.record_ledger_entry(NewAiLedgerEntry {
                    feature: feature.to_string(),
                    task_tier: tier,
                    provider_type,
                    model: model_name,
                    is_local,
                    prompt_bytes,
                    response_bytes: response.len(),
                    duration_ms,
                    success: true,
                    error_message: None,
                    prompt: user_prompt.to_string(),
                });
            }
            Err(err) => {
                self.record_ledger_entry(NewAiLedgerEntry {
                    feature: feature.to_string(),
                    task_tier: tier,
                    provider_type,
                    model: model_name,
                    is_local,
                    prompt_bytes,
                    response_bytes: 0,
                    duration_ms,
                    success: false,
                    error_message: Some(err.clone()),
                    prompt: user_prompt.to_string(),
                });
            }
        }

        result
    }

    /// Generate free-form text using the active provider
    pub async fn generate_text(
        &self,
        system_prompt: &str,
        user_prompt: &str,
        max_tokens: Option<u32>,
    ) -> Result<String, String> {
        self.generate_text_for_feature(
            "general",
            AiTaskTier::CodeReview,
            system_prompt,
            user_prompt,
            max_tokens,
        )
        .await
    }

    /// Load a GGUF model into the local inference engine.
    ///
    /// After loading, the local inference provider will report as available
    /// and can be used for commit message generation and conflict resolution.
    pub async fn load_local_model(
        &self,
        model_path: &std::path::Path,
        model_name: String,
        meta: Option<providers::LoadedModelMeta>,
    ) -> Result<(), String> {
        // Atomically claim the loading transition so concurrent callers cannot
        // both start loading the same GGUF model in parallel.
        if !self.local_provider.try_start_loading().await {
            return Err("A model is already loaded or being loaded".to_string());
        }

        let model_path = model_path.to_path_buf();

        // Run the heavy GGUF loading on a blocking thread to avoid freezing the async runtime
        let result = tokio::task::spawn_blocking(move || {
            local::GgufEngine::load(&model_path, model_name, meta)
        })
        .await
        .map_err(|e| format!("Model loading task failed: {e}"));

        match result {
            Ok(Ok(engine)) => {
                self.local_provider.set_engine(Box::new(engine)).await;
                tracing::info!("Local inference engine loaded and ready");
                Ok(())
            }
            Ok(Err(e)) | Err(e) => {
                self.local_provider.set_error().await;
                Err(e)
            }
        }
    }

    /// Unload the current local model
    pub async fn unload_local_model(&self) {
        self.local_provider.clear_engine().await;
    }

    /// Auto-detect available local providers
    pub async fn auto_detect_providers(&self) -> Vec<AiProviderType> {
        let mut available = Vec::new();

        for provider_type in [AiProviderType::Ollama, AiProviderType::LmStudio] {
            // Normally loopback and therefore always probeable, but either can
            // be pointed at a remote host in Settings.
            if !self.provider_network_allowed(provider_type) {
                continue;
            }
            if let Some(provider) = self.providers.get(&provider_type) {
                if provider.is_available().await {
                    available.push(provider_type);
                }
            }
        }

        available
    }
}

/// Global AI service state
pub type AiState = Arc<RwLock<AiService>>;

/// Truncate at or before `max_bytes` without splitting a UTF-8 character.
///
/// Slicing a `&str` at a byte index that is not a char boundary panics. The
/// truncation limits here are byte counts, so any diff or commit log over the
/// limit that contains non-ASCII text — comments, names, emoji, all routine in
/// real repositories — could land the cut mid-character and kill the command
/// task outright, leaving "Generate commit message" and "Vibe Check" dead for
/// that user whenever their diff was large.
pub(crate) fn truncate_at_char_boundary(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }

    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Create the AI service state
pub fn create_ai_state(config_dir: PathBuf) -> AiState {
    Arc::new(RwLock::new(AiService::new(config_dir)))
}

#[cfg(test)]
mod tests {

    /// Truncation limits are BYTE counts, but slicing a &str at a byte index
    /// that is not a char boundary panics. A diff over the limit containing any
    /// non-ASCII text — comments, names, emoji, all routine — could land the cut
    /// mid-character and kill the command task.
    #[test]
    fn test_truncate_at_char_boundary_never_splits_a_character() {
        // é is two bytes, so every odd cut inside the string is mid-character.
        let s = "ééééééééé";
        assert_eq!(s.len(), 18);

        for max in 0..=s.len() {
            let out = truncate_at_char_boundary(s, max);
            assert!(out.len() <= max, "must not exceed the limit");
            assert!(s.starts_with(out), "must be a prefix");
            // Round-tripping through chars proves it is valid UTF-8 at the cut.
            assert_eq!(out.chars().count() * 2, out.len());
        }
    }

    #[test]
    fn test_truncate_at_char_boundary_handles_wide_characters() {
        // A 4-byte emoji: a cut anywhere inside it must fall back to before it.
        let s = "ab🎉cd";
        assert_eq!(truncate_at_char_boundary(s, 3), "ab");
        assert_eq!(truncate_at_char_boundary(s, 4), "ab");
        assert_eq!(truncate_at_char_boundary(s, 5), "ab");
        assert_eq!(truncate_at_char_boundary(s, 6), "ab🎉");
    }

    #[tokio::test]
    async fn test_provider_handle_allows_concurrent_ai_state_write_during_verify() {
        let _guard = crate::services::security::test_support::no_policy();
        use std::sync::Arc;
        use tokio::sync::{Notify, RwLock};

        struct BlockingVerifyProvider {
            entered: Arc<Notify>,
            release: Arc<Notify>,
        }

        #[async_trait]
        impl AiProvider for BlockingVerifyProvider {
            fn provider_type(&self) -> AiProviderType {
                AiProviderType::OpenAi
            }
            fn name(&self) -> &str {
                "BlockingMock"
            }
            async fn is_available(&self) -> bool {
                true
            }
            async fn verify_connection(&self) -> Result<bool, String> {
                self.entered.notify_one();
                self.release.notified().await;
                Ok(true)
            }
            async fn list_models(&self) -> Result<Vec<String>, String> {
                Ok(vec![])
            }
            async fn generate_commit_message(
                &self,
                _diff: &str,
                _model: Option<&str>,
            ) -> Result<GeneratedCommitMessage, String> {
                unreachable!()
            }
            async fn generate_text(
                &self,
                _system: &str,
                _user: &str,
                _model: Option<&str>,
                _max_tokens: Option<u32>,
            ) -> Result<String, String> {
                unreachable!()
            }
        }

        let dir = tempfile::TempDir::new().unwrap();
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let mut svc =
            AiService::new_with_store(dir.path().to_path_buf(), Arc::new(KeyringSecretStore));
        svc.providers.insert(
            AiProviderType::OpenAi,
            Arc::new(BlockingVerifyProvider {
                entered: entered.clone(),
                release: release.clone(),
            }),
        );
        let state: AiState = Arc::new(RwLock::new(svc));

        // Invoke the production test_ai_provider_in path directly so any regression
        // that holds the AiState read lock across verify_connection().await fails this test.
        let state_for_verify = state.clone();
        let verify_task = tokio::spawn(async move {
            crate::commands::ai::test_ai_provider_in(&state_for_verify, AiProviderType::OpenAi)
                .await
                .unwrap()
        });

        entered.notified().await;

        // While verify_connection() is actively awaiting network I/O, AiState::write() must succeed immediately
        let write_result =
            tokio::time::timeout(std::time::Duration::from_millis(200), state.write()).await;
        assert!(
            write_result.is_ok(),
            "AiState write lock must not be blocked while verify_connection() is in flight"
        );
        drop(write_result);

        release.notify_one();
        assert!(verify_task.await.unwrap());
    }

    #[test]
    fn test_truncate_at_char_boundary_returns_short_input_unchanged() {
        assert_eq!(truncate_at_char_boundary("abc", 10), "abc");
        assert_eq!(truncate_at_char_boundary("abc", 3), "abc");
    }
    use super::*;
    use crate::services::security::test_support::no_policy;

    #[test]
    fn test_provider_type_display_name() {
        assert_eq!(AiProviderType::Ollama.display_name(), "Ollama");
        assert_eq!(AiProviderType::OpenAi.display_name(), "OpenAI");
        assert_eq!(AiProviderType::Anthropic.display_name(), "Anthropic Claude");
    }

    #[test]
    fn test_provider_type_requires_api_key() {
        assert!(!AiProviderType::Ollama.requires_api_key());
        assert!(!AiProviderType::LmStudio.requires_api_key());
        assert!(!AiProviderType::LocalInference.requires_api_key());
        assert!(AiProviderType::OpenAi.requires_api_key());
        assert!(AiProviderType::Anthropic.requires_api_key());
        assert!(AiProviderType::GoogleGemini.requires_api_key());
    }

    #[test]
    fn test_local_inference_provider_type() {
        assert_eq!(
            AiProviderType::LocalInference.display_name(),
            "Local AI (Embedded)"
        );
        assert_eq!(AiProviderType::LocalInference.default_model(), "local");
        assert_eq!(AiProviderType::LocalInference.default_endpoint(), "");
    }

    #[test]
    fn test_all_providers_includes_local() {
        let all = AiProviderType::all();
        assert!(all.contains(&AiProviderType::LocalInference));
        assert_eq!(all.len(), 7);
    }

    /// A provider that is always available and answers instantly, standing in
    /// for a configured cloud provider without touching the network.
    struct StubProvider;

    #[async_trait]
    impl AiProvider for StubProvider {
        fn provider_type(&self) -> AiProviderType {
            AiProviderType::Anthropic
        }

        fn name(&self) -> &str {
            "stub"
        }

        async fn is_available(&self) -> bool {
            true
        }

        async fn list_models(&self) -> Result<Vec<String>, String> {
            Ok(vec![])
        }

        async fn generate_commit_message(
            &self,
            _diff: &str,
            _model: Option<&str>,
        ) -> Result<GeneratedCommitMessage, String> {
            Ok(GeneratedCommitMessage {
                summary: "feat: stub".to_string(),
                body: None,
            })
        }

        async fn generate_text(
            &self,
            _system_prompt: &str,
            _user_prompt: &str,
            _model: Option<&str>,
            _max_tokens: Option<u32>,
        ) -> Result<String, String> {
            Ok("stub text".to_string())
        }
    }

    /// Write a model directory that `list_downloaded` reports as downloaded,
    /// with a `model.gguf` that is not a valid GGUF so any attempted load fails
    /// fast. The engine leaving `Unloaded` is the observable "a load was
    /// attempted"; the load itself never succeeds.
    fn write_downloaded_model(models_dir: &std::path::Path) {
        let dir = models_dir.join("tiny-test");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("model_meta.json"),
            r#"{
                "id": "tiny-test",
                "displayName": "Tiny Test",
                "sizeBytes": 1,
                "sha256": "",
                "architecture": "llama",
                "contextLength": 512
            }"#,
        )
        .unwrap();
        std::fs::write(dir.join("model.gguf"), b"not a gguf file").unwrap();
    }

    /// An AiService with one downloaded-but-unloaded local model and no
    /// reachable network providers.
    async fn service_fixture() -> (AiService, tempfile::TempDir, tempfile::TempDir) {
        let config_dir = tempfile::tempdir().unwrap();
        let models_dir = tempfile::tempdir().unwrap();
        write_downloaded_model(models_dir.path());

        let mut service = AiService::new(config_dir.path().to_path_buf());
        service.set_local_ai_state(crate::commands::local_ai::create_local_ai_state(
            models_dir.path().to_path_buf(),
        ));
        // Point the endpoint-probing providers at a closed port so
        // `is_available` fails instantly and without leaving the machine.
        // These call `init_providers`, so they must precede any stub insert.
        service
            .set_endpoint(AiProviderType::Ollama, Some("http://127.0.0.1:1".into()))
            .unwrap();
        service
            .set_endpoint(AiProviderType::LmStudio, Some("http://127.0.0.1:1".into()))
            .unwrap();

        (service, config_dir, models_dir)
    }

    /// A downloaded GGUF must not be loaded into RAM/GPU when the active
    /// provider is a cloud one that is about to serve the request — that also
    /// silently undid the Settings "Unload" button on the next AI action.
    #[tokio::test]
    async fn test_generate_commit_message_does_not_load_local_when_another_provider_serves() {
        let _policy = no_policy();
        let (mut service, _config_dir, _models_dir) = service_fixture().await;
        service
            .set_active_provider(AiProviderType::Anthropic)
            .unwrap();
        service
            .providers
            .insert(AiProviderType::Anthropic, std::sync::Arc::new(StubProvider));

        let result = service
            .generate_commit_message("diff --git a/a b/a".to_string())
            .await;

        assert_eq!(result.unwrap().summary, "feat: stub");
        assert_eq!(
            service.get_local_model_status().await,
            providers::LocalModelStatus::Unloaded,
            "no local model load may be attempted when another provider serves"
        );
    }

    /// `generate_text` backs changelog, vibe check, PR description and conflict
    /// explain, and had the same unconditional load.
    #[tokio::test]
    async fn test_generate_text_does_not_load_local_when_another_provider_serves() {
        let _policy = no_policy();
        let (mut service, _config_dir, _models_dir) = service_fixture().await;
        service
            .set_active_provider(AiProviderType::Anthropic)
            .unwrap();
        service
            .providers
            .insert(AiProviderType::Anthropic, std::sync::Arc::new(StubProvider));

        let result = service.generate_text("sys", "user", Some(100)).await;

        assert_eq!(result.unwrap(), "stub text");
        assert_eq!(
            service.get_local_model_status().await,
            providers::LocalModelStatus::Unloaded,
            "no local model load may be attempted when another provider serves"
        );
    }

    /// Guard against over-gating: with nothing else configured, the downloaded
    /// local model is still the candidate and must still be lazily loaded.
    #[tokio::test]
    async fn test_generate_commit_message_still_lazy_loads_local_when_nothing_else_available() {
        let _policy = no_policy();
        let (service, _config_dir, _models_dir) = service_fixture().await;

        let err = service
            .generate_commit_message("diff --git a/a b/a".to_string())
            .await
            .unwrap_err();

        assert_eq!(
            err,
            "No AI provider available. Please configure a provider in Settings."
        );
        assert_ne!(
            service.get_local_model_status().await,
            providers::LocalModelStatus::Unloaded,
            "the local model is the only candidate, so a load must be attempted"
        );
    }

    /// When the user explicitly chose local inference, it is loaded even
    /// though another provider is configured — but a failed load must not
    /// silently substitute that other provider. Selecting a provider in
    /// Settings is honoured exactly, in both directions.
    #[tokio::test]
    async fn test_local_active_provider_is_loaded_and_errors_when_it_cannot_load() {
        let _policy = no_policy();
        let (mut service, _config_dir, _models_dir) = service_fixture().await;
        service
            .set_active_provider(AiProviderType::LocalInference)
            .unwrap();
        service
            .providers
            .insert(AiProviderType::Anthropic, std::sync::Arc::new(StubProvider));

        let err = service
            .generate_commit_message("diff --git a/a b/a".to_string())
            .await
            .unwrap_err();

        assert_ne!(
            service.get_local_model_status().await,
            providers::LocalModelStatus::Unloaded,
            "the user's chosen local model must still be loaded"
        );
        assert!(err.contains("Local AI"), "{err}");
    }

    /// When a *different* provider is explicitly chosen and unreachable, the
    /// request must fail naming that provider — not silently substitute the
    /// local model. Loading a GGUF on its behalf would also undo an explicit
    /// Settings "Unload" the next time this provider comes back, and would
    /// perform a needless multi-gigabyte load for a provider the user never
    /// selected.
    #[tokio::test]
    async fn test_unavailable_active_provider_does_not_fall_back_to_local_model() {
        let _policy = no_policy();
        let (mut service, _config_dir, _models_dir) = service_fixture().await;
        // Ollama is the chosen provider but its endpoint is a closed port.
        service.set_active_provider(AiProviderType::Ollama).unwrap();
        // ...while a stale cloud key is still configured behind it.
        service
            .providers
            .insert(AiProviderType::Anthropic, std::sync::Arc::new(StubProvider));

        let err = service
            .generate_commit_message("diff --git a/a b/a".to_string())
            .await
            .unwrap_err();

        assert_eq!(
            service.get_local_model_status().await,
            providers::LocalModelStatus::Unloaded,
            "a non-active local model must not be loaded on behalf of a different chosen provider"
        );
        assert!(err.contains("Ollama"), "{err}");
    }

    // --- Provider resolution -------------------------------------------------
    //
    // A provider picked in Settings is a privacy decision, not a preference:
    // falling through to a cloud provider whose key happens to be saved would
    // ship the staged diff, conflict contents or commit log somewhere the user
    // never chose. These tests pin that the choice is honoured exactly, and
    // that the scan still runs when nothing has been chosen.

    /// A service whose probing providers point at a closed port, so a real
    /// Ollama/LM Studio on the machine running the tests cannot be picked up.
    fn test_service(dir: &tempfile::TempDir) -> AiService {
        let mut service = AiService::new(dir.path().to_path_buf());
        for pt in [AiProviderType::Ollama, AiProviderType::LmStudio] {
            service.config.providers.entry(pt).or_default().endpoint =
                Some("http://127.0.0.1:1".to_string());
        }
        service.init_providers();
        service
    }

    fn set_key(service: &mut AiService, pt: AiProviderType, key: &str) {
        service.config.providers.entry(pt).or_default().api_key = Some(key.to_string());
        service.init_providers();
    }

    /// Point a keyed cloud provider at a closed port so that, if resolution
    /// ever did fall through to it, the failure stays on this machine.
    fn dead_end(service: &mut AiService, pt: AiProviderType) {
        service.config.providers.entry(pt).or_default().endpoint =
            Some("http://127.0.0.1:1".to_string());
        service.init_providers();
    }

    #[tokio::test]
    async fn resolve_provider_refuses_to_substitute_an_unchosen_provider() {
        let _policy = no_policy();
        let dir = tempfile::tempdir().unwrap();
        let mut service = test_service(&dir);
        set_key(&mut service, AiProviderType::GoogleGemini, "test-key");
        // Chosen provider has no key, so it is unavailable — while Gemini,
        // configured at some point in the past, reports available.
        service.config.active_provider = Some(AiProviderType::Anthropic);

        let err = service
            .resolve_provider()
            .await
            .map(|(_, pt)| pt)
            .unwrap_err();
        assert!(err.contains("Anthropic Claude"), "{err}");
        assert!(err.contains("Settings"), "{err}");
    }

    #[tokio::test]
    async fn generate_commit_message_never_hands_the_diff_to_a_substitute_provider() {
        let _policy = no_policy();
        let dir = tempfile::tempdir().unwrap();
        let mut service = test_service(&dir);
        set_key(&mut service, AiProviderType::GoogleGemini, "test-key");
        dead_end(&mut service, AiProviderType::GoogleGemini);
        service.config.active_provider = Some(AiProviderType::Anthropic);

        let err = service
            .generate_commit_message("diff --git a/a.rs b/a.rs\n+secret\n".to_string())
            .await
            .unwrap_err();
        assert!(err.contains("Anthropic Claude"), "{err}");
        assert!(!err.to_lowercase().contains("gemini"), "{err}");
    }

    #[tokio::test]
    async fn generate_text_never_hands_the_prompt_to_a_substitute_provider() {
        let _policy = no_policy();
        let dir = tempfile::tempdir().unwrap();
        let mut service = test_service(&dir);
        set_key(&mut service, AiProviderType::GoogleGemini, "test-key");
        dead_end(&mut service, AiProviderType::GoogleGemini);
        service.config.active_provider = Some(AiProviderType::Anthropic);

        let err = service
            .generate_text(
                CONFLICT_RESOLUTION_PROMPT,
                "<<<<<<< ours\nsecret\n=======\ntheirs\n>>>>>>>",
                None,
            )
            .await
            .unwrap_err();
        assert!(err.contains("Anthropic Claude"), "{err}");
        assert!(!err.to_lowercase().contains("gemini"), "{err}");
    }

    #[tokio::test]
    async fn resolve_provider_error_points_at_the_local_model_step() {
        let _policy = no_policy();
        let dir = tempfile::tempdir().unwrap();
        let mut service = test_service(&dir);
        set_key(&mut service, AiProviderType::GoogleGemini, "test-key");
        // Local AI selected, no engine loaded.
        service.config.active_provider = Some(AiProviderType::LocalInference);

        let err = service
            .resolve_provider()
            .await
            .map(|(_, pt)| pt)
            .unwrap_err();
        assert!(err.contains("Settings > Local AI"), "{err}");
    }

    #[tokio::test]
    async fn resolve_provider_uses_the_provider_the_user_selected() {
        let _policy = no_policy();
        let dir = tempfile::tempdir().unwrap();
        let mut service = test_service(&dir);
        set_key(&mut service, AiProviderType::Anthropic, "test-key");
        set_key(&mut service, AiProviderType::GoogleGemini, "test-key");
        service.config.active_provider = Some(AiProviderType::Anthropic);

        let (_, pt) = service
            .resolve_provider()
            .await
            .expect("chosen provider is available");
        assert_eq!(pt, AiProviderType::Anthropic);
    }

    #[tokio::test]
    async fn resolve_provider_still_scans_when_nothing_is_selected() {
        let _policy = no_policy();
        let dir = tempfile::tempdir().unwrap();
        let mut service = test_service(&dir);
        assert!(service.config.active_provider.is_none());
        set_key(&mut service, AiProviderType::GoogleGemini, "test-key");

        let (_, pt) = service
            .resolve_provider()
            .await
            .expect("a configured provider should still be found");
        assert_eq!(pt, AiProviderType::GoogleGemini);
        assert!(service.find_available_provider().await.is_some());
    }

    // --- Local-model availability -------------------------------------------
    //
    // A local GGUF model is never loaded at startup (see
    // `ensure_local_model_loaded`): loading is deferred to the first inference
    // request. These tests pin that a downloaded-but-unloaded model still
    // reports as available, and that a half-deleted model directory does not.

    /// Build an `AiService` with no configured cloud provider, wired to a
    /// models directory under `models_dir`.
    fn service_with_models(models_dir: std::path::PathBuf) -> (AiService, tempfile::TempDir) {
        let config_dir = tempfile::tempdir().unwrap();
        let mut service = AiService::new(config_dir.path().to_path_buf());
        service.set_local_ai_state(crate::commands::local_ai::create_local_ai_state(models_dir));
        (service, config_dir)
    }

    /// Write a model directory the way `ModelManager` lays one out. Without the
    /// GGUF file it is the half-downloaded/half-deleted shape that
    /// `list_downloaded` reports as `ModelStatus::Error`.
    fn write_model(models_dir: &std::path::Path, id: &str, with_gguf: bool) {
        let model_dir = models_dir.join(id);
        std::fs::create_dir_all(&model_dir).unwrap();
        let meta = format!(
            r#"{{
                "id": "{id}",
                "displayName": "Test Model",
                "sizeBytes": 9,
                "sha256": "abc",
                "architecture": "test",
                "contextLength": 2048
            }}"#
        );
        std::fs::write(model_dir.join("model_meta.json"), meta).unwrap();
        if with_gguf {
            std::fs::write(model_dir.join("model.gguf"), b"fake data").unwrap();
        }
    }

    #[tokio::test]
    async fn test_downloaded_but_unloaded_local_model_counts_as_available() {
        let _policy = no_policy();
        let models = tempfile::tempdir().unwrap();
        write_model(models.path(), "ready-model", true);
        let (service, _cfg) = service_with_models(models.path().to_path_buf());

        // Nothing has been loaded: this is the state after every app restart.
        assert!(!service
            .test_provider(AiProviderType::LocalInference)
            .await
            .unwrap());
        assert_eq!(
            service.get_local_model_status().await,
            providers::LocalModelStatus::Unloaded
        );

        // ...yet a generate request would lazily load it and succeed, so the
        // `is_ai_available` command must not report AI as unconfigured.
        assert!(service.has_loadable_local_model().await);
        assert!(service.has_available_provider().await);
    }

    #[tokio::test]
    async fn test_no_downloaded_model_is_not_loadable() {
        // An empty models directory.
        let models = tempfile::tempdir().unwrap();
        let (service, _cfg) = service_with_models(models.path().to_path_buf());
        assert!(!service.has_loadable_local_model().await);

        // ...and the pre-wiring state, before `set_local_ai_state` is called.
        let config_dir = tempfile::tempdir().unwrap();
        let unwired = AiService::new(config_dir.path().to_path_buf());
        assert!(!unwired.has_loadable_local_model().await);
    }

    #[tokio::test]
    async fn test_model_directory_without_gguf_is_not_loadable() {
        // Metadata left behind without the weights: nothing can be loaded from
        // it, so it must not light up the AI affordances.
        let models = tempfile::tempdir().unwrap();
        write_model(models.path(), "broken-model", false);
        let (service, _cfg) = service_with_models(models.path().to_path_buf());

        assert!(!service.has_loadable_local_model().await);
    }

    #[tokio::test]
    async fn test_downloaded_local_model_does_not_cover_a_different_chosen_provider() {
        let _policy = no_policy();
        // A local model is downloaded, but the user picked a cloud provider that
        // is not reachable. A request would fail rather than quietly run on the
        // local model, so availability must report false — otherwise the AI
        // affordances light up and every click errors.
        let models = tempfile::tempdir().unwrap();
        write_model(models.path(), "ready-model", true);
        let (mut service, _cfg) = service_with_models(models.path().to_path_buf());
        service.config.active_provider = Some(AiProviderType::Anthropic);

        assert!(service.has_loadable_local_model().await);
        assert!(!service.has_available_provider().await);
        let reason = service.unavailable_reason().await.expect("unavailable");
        assert!(reason.contains("Anthropic Claude"), "{reason}");
    }

    #[tokio::test]
    async fn test_downloaded_local_model_covers_local_inference_when_chosen() {
        let _policy = no_policy();
        let models = tempfile::tempdir().unwrap();
        write_model(models.path(), "ready-model", true);
        let (mut service, _cfg) = service_with_models(models.path().to_path_buf());
        service.config.active_provider = Some(AiProviderType::LocalInference);

        assert!(service.has_available_provider().await);
        assert!(service.unavailable_reason().await.is_none());
    }

    #[tokio::test]
    async fn test_unavailable_reason_is_generic_when_nothing_is_configured() {
        let _policy = no_policy();
        let dir = tempfile::tempdir().unwrap();
        let service = test_service(&dir);
        assert!(service.config.active_provider.is_none());

        let reason = service.unavailable_reason().await.expect("unavailable");
        assert!(reason.contains("No AI provider available"), "{reason}");
    }

    #[tokio::test]
    async fn test_unavailable_reason_is_none_for_the_chosen_provider() {
        let _policy = no_policy();
        let dir = tempfile::tempdir().unwrap();
        let mut service = test_service(&dir);
        set_key(&mut service, AiProviderType::Anthropic, "test-key");
        service.config.active_provider = Some(AiProviderType::Anthropic);

        assert!(service.unavailable_reason().await.is_none());
        assert!(service.has_available_provider().await);
    }

    #[tokio::test]
    async fn test_ensure_local_model_loaded_skips_a_model_with_no_gguf() {
        let models = tempfile::tempdir().unwrap();
        write_model(models.path(), "broken-model", false);
        let (service, _cfg) = service_with_models(models.path().to_path_buf());

        // Attempting to load the missing GGUF would fail and leave the provider
        // parked in `Error`; it must be skipped instead.
        assert!(service.ensure_local_model_loaded().await.is_ok());
        assert_eq!(
            service.get_local_model_status().await,
            providers::LocalModelStatus::Unloaded
        );
    }

    #[tokio::test]
    async fn test_task_route_override_and_refusal() {
        let _policy = no_policy();
        let dir = tempfile::tempdir().unwrap();
        let mut service = test_service(&dir);
        set_key(&mut service, AiProviderType::Anthropic, "test-key");
        set_key(&mut service, AiProviderType::GoogleGemini, "test-key");
        service.config.active_provider = Some(AiProviderType::Anthropic);

        // Route FastText to GoogleGemini with a specific model
        service
            .set_task_route(
                AiTaskTier::FastText,
                Some(AiTaskRoute {
                    provider: AiProviderType::GoogleGemini,
                    model: Some("gemini-4-neon".to_string()),
                }),
            )
            .unwrap();

        let (_, pt_fast, model_fast) = service
            .resolve_provider_for_tier(AiTaskTier::FastText)
            .await
            .unwrap();
        assert_eq!(pt_fast, AiProviderType::GoogleGemini);
        assert_eq!(model_fast.as_deref(), Some("gemini-4-neon"));
        assert_eq!(
            service.endpoint_for_tier(AiTaskTier::FastText).as_deref(),
            Some(AiProviderType::GoogleGemini.default_endpoint())
        );

        // CodeReview has no override, so it uses active provider (Anthropic)
        let (_, pt_review, _) = service
            .resolve_provider_for_tier(AiTaskTier::CodeReview)
            .await
            .unwrap();
        assert_eq!(pt_review, AiProviderType::Anthropic);
        assert_eq!(
            service.endpoint_for_tier(AiTaskTier::CodeReview).as_deref(),
            Some(AiProviderType::Anthropic.default_endpoint())
        );

        // An explicitly routed provider that is unavailable MUST refuse rather
        // than silently falling back to the global default (especially preventing
        // local-only task routes from silently leaking diffs to a cloud provider).
        service
            .set_task_route(
                AiTaskTier::ReasoningMerge,
                Some(AiTaskRoute {
                    provider: AiProviderType::LocalInference,
                    model: None,
                }),
            )
            .unwrap();
        let err = match service
            .resolve_provider_for_tier(AiTaskTier::ReasoningMerge)
            .await
        {
            Ok((_, pt, _)) => panic!("expected refusal, got {:?}", pt),
            Err(e) => e,
        };
        assert!(err.contains("Local AI (Embedded)"));
        assert!(err.contains("Settings > Local AI"));

        // API-key provider routed for a tier without a key refuses with key hint
        service
            .set_task_route(
                AiTaskTier::ReasoningMerge,
                Some(AiTaskRoute {
                    provider: AiProviderType::OpenAi,
                    model: None,
                }),
            )
            .unwrap();
        let api_err = match service
            .resolve_provider_for_tier(AiTaskTier::ReasoningMerge)
            .await
        {
            Ok((_, pt, _)) => panic!("expected refusal, got {:?}", pt),
            Err(e) => e,
        };
        assert!(api_err.contains("OpenAI"));
        assert!(api_err.contains("API key"));

        // Local server provider (Ollama) routed for a tier when unreachable refuses with running hint
        service
            .set_endpoint(
                AiProviderType::Ollama,
                Some("http://127.0.0.1:1".to_string()),
            )
            .unwrap();
        service
            .set_task_route(
                AiTaskTier::ReasoningMerge,
                Some(AiTaskRoute {
                    provider: AiProviderType::Ollama,
                    model: None,
                }),
            )
            .unwrap();
        let local_err = match service
            .resolve_provider_for_tier(AiTaskTier::ReasoningMerge)
            .await
        {
            Ok((_, pt, _)) => panic!("expected refusal, got {:?}", pt),
            Err(e) => e,
        };
        assert!(local_err.contains("Ollama"));
        assert!(local_err.contains("running"));

        // Cloud task route blocked by offline mode refuses with security explanation
        drop(_policy);
        let _offline = crate::services::security::test_support::offline();
        let blocked_err = match service
            .resolve_provider_for_tier(AiTaskTier::FastText)
            .await
        {
            Ok((_, pt, _)) => panic!("expected security refusal, got {:?}", pt),
            Err(e) => e,
        };
        assert!(blocked_err.contains("security settings"));
        assert!(
            !service
                .has_available_provider_for_tier(AiTaskTier::FastText)
                .await
        );

        // Clearing a task route removes it and persists to disk
        assert!(service
            .get_task_routes()
            .contains_key(&AiTaskTier::FastText));
        service.set_task_route(AiTaskTier::FastText, None).unwrap();
        assert!(!service
            .get_task_routes()
            .contains_key(&AiTaskTier::FastText));
    }

    #[tokio::test]
    async fn test_copilot_partial_allowlist_blocks_with_network_blocked_and_cites_exchange_host() {
        let _policy =
            crate::services::security::test_support::allowlist(&["api.githubcopilot.com"]);
        let dir = tempfile::tempdir().unwrap();
        let mut service = test_service(&dir);
        set_key(
            &mut service,
            AiProviderType::GithubCopilot,
            "gho_test_token",
        );
        service.config.active_provider = Some(AiProviderType::GithubCopilot);

        // guard_tier_network must fail with NetworkBlocked citing api.github.com
        let tier_err = service
            .guard_tier_network(AiTaskTier::FastText)
            .unwrap_err();
        assert!(
            matches!(tier_err, crate::error::GitnadoError::NetworkBlocked(_)),
            "expected NetworkBlocked, got {:?}",
            tier_err
        );
        assert!(
            tier_err.to_string().contains("api.github.com"),
            "expected blocked host api.github.com in {:?}",
            tier_err
        );

        // resolve_provider and resolve_provider_for_tier must also cite api.github.com
        let active_err = match service.resolve_provider().await {
            Ok(_) => panic!("expected security refusal"),
            Err(e) => e,
        };
        assert!(
            active_err.contains("api.github.com"),
            "expected api.github.com in active refusal, got: {}",
            active_err
        );

        service
            .set_task_route(
                AiTaskTier::CodeReview,
                Some(AiTaskRoute {
                    provider: AiProviderType::GithubCopilot,
                    model: None,
                }),
            )
            .unwrap();
        let routed_err = match service
            .resolve_provider_for_tier(AiTaskTier::CodeReview)
            .await
        {
            Ok(_) => panic!("expected security refusal"),
            Err(e) => e,
        };
        assert!(
            routed_err.contains("api.github.com"),
            "expected api.github.com in routed refusal, got: {}",
            routed_err
        );
    }

    #[tokio::test]
    async fn test_has_available_provider_for_tier_ignores_broken_global_provider() {
        let _policy = no_policy();
        let dir = tempfile::tempdir().unwrap();
        let mut service = test_service(&dir);
        // Active provider is OpenAI with NO API key (unavailable)
        service.config.active_provider = Some(AiProviderType::OpenAi);
        assert!(!service.has_available_provider().await);

        // Route ReasoningMerge explicitly to Anthropic WITH a key (available)
        set_key(&mut service, AiProviderType::Anthropic, "test-key");
        service
            .set_task_route(
                AiTaskTier::ReasoningMerge,
                Some(AiTaskRoute {
                    provider: AiProviderType::Anthropic,
                    model: None,
                }),
            )
            .unwrap();

        assert!(
            service
                .has_available_provider_for_tier(AiTaskTier::ReasoningMerge)
                .await
        );
        // Unrouted tier still sees the unavailable global active provider
        assert!(
            !service
                .has_available_provider_for_tier(AiTaskTier::CodeReview)
                .await
        );
    }

    #[tokio::test]
    async fn test_ledger_recording_and_privacy_badge() {
        let _policy = no_policy();
        let (mut service, _config_dir, _models_dir) = service_fixture().await;
        service
            .set_active_provider(AiProviderType::Anthropic)
            .unwrap();
        service
            .providers
            .insert(AiProviderType::Anthropic, std::sync::Arc::new(StubProvider));

        let badge = service
            .active_route_info(Some(AiTaskTier::FastText))
            .await
            .unwrap();
        assert_eq!(badge.provider_type, AiProviderType::Anthropic);
        assert!(!badge.is_local);
        assert_eq!(badge.tier, Some(AiTaskTier::FastText));

        let _ = service
            .generate_commit_message("diff --git a/x b/x".to_string())
            .await
            .unwrap();
        let _ = service
            .generate_text_for_feature(
                "vibe_check",
                AiTaskTier::CodeReview,
                "sys",
                "user diff",
                Some(100),
            )
            .await
            .unwrap();

        let entries = service.get_ledger();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].feature, "vibe_check");
        assert_eq!(entries[0].task_tier, AiTaskTier::CodeReview);
        assert_eq!(entries[1].feature, "commit_message");
        assert_eq!(entries[1].task_tier, AiTaskTier::FastText);

        let summary = service.get_privacy_summary();
        assert_eq!(summary.total_calls, 2);
        assert_eq!(summary.cloud_calls, 2);
        assert_eq!(summary.local_calls, 0);

        service.clear_ledger();
        assert!(service.get_ledger().is_empty());
    }

    mod api_key_storage {
        use super::*;
        use crate::services::ai::config::tests::MemorySecretStore;
        use std::sync::atomic::Ordering;
        use std::sync::Arc;

        fn store_service(dir: &tempfile::TempDir, store: &Arc<MemorySecretStore>) -> AiService {
            AiService::new_with_store(dir.path().to_path_buf(), store.clone())
        }

        #[test]
        fn set_api_key_goes_to_keyring_not_disk_and_survives_reload() {
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(MemorySecretStore::default());
            let mut service = store_service(&dir, &store);

            service
                .set_api_key(AiProviderType::OpenAi, Some("sk-new".to_string()))
                .unwrap();

            let raw = std::fs::read_to_string(dir.path().join("ai_config.json")).unwrap();
            assert!(!raw.contains("sk-new"));
            assert_eq!(service.config.active_provider, Some(AiProviderType::OpenAi));
            let reloaded = store_service(&dir, &store);
            assert_eq!(
                reloaded.config.providers[&AiProviderType::OpenAi]
                    .api_key
                    .as_deref(),
                Some("sk-new")
            );
        }

        #[test]
        fn set_api_key_keyring_failure_is_surfaced_and_changes_nothing() {
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(MemorySecretStore::default());
            let mut service = store_service(&dir, &store);
            store.fail.store(true, Ordering::SeqCst);

            let err = service
                .set_api_key(AiProviderType::OpenAi, Some("sk-new".to_string()))
                .unwrap_err();

            assert!(err.contains("OS keyring"));
            assert!(!service
                .config
                .providers
                .contains_key(&AiProviderType::OpenAi));
            assert!(!dir.path().join("ai_config.json").exists());
        }

        #[test]
        fn local_provider_settings_can_be_saved_when_keyring_is_unavailable() {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(
                dir.path().join("ai_config.json"),
                r#"{"activeProvider":"ollama","providers":{"ollama":{"enabled":true,"model":"llama3.2"},"open_ai":{"enabled":false}}}"#,
            )
            .unwrap();
            let store = Arc::new(MemorySecretStore::default());
            store.fail.store(true, Ordering::SeqCst);
            let mut service = store_service(&dir, &store);

            service.set_active_provider(AiProviderType::Ollama).unwrap();

            assert_eq!(service.config.active_provider, Some(AiProviderType::Ollama));
            assert!(service
                .config
                .key_errors
                .contains_key(&AiProviderType::OpenAi));
            let raw = std::fs::read_to_string(dir.path().join("ai_config.json")).unwrap();
            assert!(raw.contains("llama3.2"));
        }

        #[test]
        fn clearing_api_key_deletes_it_from_keyring() {
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(MemorySecretStore::default());
            let mut service = store_service(&dir, &store);
            service
                .set_api_key(AiProviderType::Anthropic, Some("k".to_string()))
                .unwrap();

            service
                .set_api_key(AiProviderType::Anthropic, None)
                .unwrap();

            assert!(store.secrets.lock().unwrap().is_empty());
            assert!(service.config.providers[&AiProviderType::Anthropic]
                .api_key
                .is_none());
        }

        #[tokio::test]
        async fn provider_info_reports_keyring_failure() {
            let _policy = no_policy();
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(
                dir.path().join("ai_config.json"),
                r#"{"activeProvider":"ollama","providers":{"ollama":{"enabled":true,"model":"llama3.2"},"open_ai":{"enabled":true}}}"#,
            )
            .unwrap();
            let store = Arc::new(MemorySecretStore::default());
            store.fail.store(true, Ordering::SeqCst);
            let service = store_service(&dir, &store);

            let infos = service.get_providers_info().await;

            let openai = infos
                .iter()
                .find(|i| i.provider_type == AiProviderType::OpenAi)
                .unwrap();
            assert!(openai.key_error.as_deref().unwrap().contains("keyring"));
            assert!(infos
                .iter()
                .filter(|i| !i.requires_api_key)
                .all(|i| i.key_error.is_none()));
        }

        #[test]
        fn blank_api_key_clears_instead_of_storing_an_empty_secret() {
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(MemorySecretStore::default());
            let mut service = store_service(&dir, &store);
            service
                .set_api_key(AiProviderType::OpenAi, Some("k".to_string()))
                .unwrap();

            service
                .set_api_key(AiProviderType::OpenAi, Some("  ".to_string()))
                .unwrap();

            assert!(store.secrets.lock().unwrap().is_empty());
            assert!(service.config.providers[&AiProviderType::OpenAi]
                .api_key
                .is_none());
        }

        #[test]
        fn unreadable_keyring_blocks_saves_so_legacy_key_is_not_lost() {
            let dir = tempfile::tempdir().unwrap();
            let legacy = r#"{"activeProvider":"open_ai","providers":{"open_ai":{"enabled":true,"model":"gpt-4o","endpoint":"https://example.test","apiKey":"sk-legacy"},"ollama":{"enabled":true,"model":"llama3.2"}}}"#;
            std::fs::write(dir.path().join("ai_config.json"), legacy).unwrap();
            let store = Arc::new(MemorySecretStore::default());
            store.fail.store(true, Ordering::SeqCst);
            let mut service = store_service(&dir, &store);

            assert_eq!(service.config.active_provider, Some(AiProviderType::OpenAi));
            assert_eq!(
                service.config.providers[&AiProviderType::OpenAi]
                    .model
                    .as_deref(),
                Some("gpt-4o")
            );
            assert_eq!(
                service.config.providers[&AiProviderType::OpenAi]
                    .endpoint
                    .as_deref(),
                Some("https://example.test")
            );
            assert_eq!(
                service.config.providers[&AiProviderType::OpenAi]
                    .api_key
                    .as_deref(),
                Some("sk-legacy")
            );
            assert_eq!(
                service.config.providers[&AiProviderType::Ollama]
                    .model
                    .as_deref(),
                Some("llama3.2")
            );
            assert!(service.set_active_provider(AiProviderType::Ollama).is_err());
            assert_eq!(service.config.active_provider, Some(AiProviderType::OpenAi));
            assert!(service
                .set_model(AiProviderType::OpenAi, Some("changed".to_string()))
                .is_err());
            assert_eq!(
                service.config.providers[&AiProviderType::OpenAi]
                    .model
                    .as_deref(),
                Some("gpt-4o")
            );
            assert!(service
                .set_endpoint(
                    AiProviderType::OpenAi,
                    Some("https://changed.example.test".to_string())
                )
                .is_err());
            assert_eq!(
                service.config.providers[&AiProviderType::OpenAi]
                    .endpoint
                    .as_deref(),
                Some("https://example.test")
            );
            assert!(service
                .set_task_route(
                    AiTaskTier::FastText,
                    Some(AiTaskRoute {
                        provider: AiProviderType::Ollama,
                        model: None,
                    })
                )
                .is_err());
            assert!(service.config.task_routes.is_empty());
            assert!(service
                .set_api_key(AiProviderType::OpenAi, Some("x".to_string()))
                .is_err());

            let raw = std::fs::read_to_string(dir.path().join("ai_config.json")).unwrap();
            assert_eq!(raw, legacy);
        }

        #[test]
        fn config_setters_do_not_mutate_memory_when_disk_save_fails() {
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(MemorySecretStore::default());
            let mut service = store_service(&dir, &store);
            service.set_active_provider(AiProviderType::Ollama).unwrap();
            service
                .set_model(AiProviderType::Ollama, Some("llama3.2".to_string()))
                .unwrap();

            // Point config_dir at an existing regular file so save() fails on write.
            let blocking_file = dir.path().join("not-a-directory");
            std::fs::write(&blocking_file, "blocker").unwrap();
            service.config_dir = blocking_file;

            assert!(service.set_active_provider(AiProviderType::OpenAi).is_err());
            assert_eq!(service.config.active_provider, Some(AiProviderType::Ollama));

            assert!(service
                .set_model(AiProviderType::Ollama, Some("other-model".to_string()))
                .is_err());
            assert_eq!(
                service.config.providers[&AiProviderType::Ollama]
                    .model
                    .as_deref(),
                Some("llama3.2")
            );

            assert!(service
                .set_endpoint(
                    AiProviderType::Ollama,
                    Some("http://127.0.0.1:9999".to_string())
                )
                .is_err());
            assert!(service.config.providers[&AiProviderType::Ollama]
                .endpoint
                .is_none());

            assert!(service
                .set_task_route(
                    AiTaskTier::FastText,
                    Some(AiTaskRoute {
                        provider: AiProviderType::OpenAi,
                        model: Some("gpt-5.4-mini".to_string()),
                    })
                )
                .is_err());
            assert!(service.config.task_routes.is_empty());
        }

        #[test]
        fn set_api_key_rolls_back_keyring_and_memory_when_disk_save_fails() {
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(MemorySecretStore::default());
            let mut service = store_service(&dir, &store);

            // Seed an existing key for Anthropic before making disk writes fail
            service
                .set_api_key(AiProviderType::Anthropic, Some("sk-old".to_string()))
                .unwrap();

            let blocking_file = dir.path().join("not-a-directory");
            std::fs::write(&blocking_file, "blocker").unwrap();
            service.config_dir = blocking_file;

            // 1. First-time setup failure removes newly written secret from keyring
            assert!(service
                .set_api_key(AiProviderType::OpenAi, Some("sk-new".to_string()))
                .is_err());
            assert!(store
                .secrets
                .lock()
                .unwrap()
                .get(&config::api_key_account(AiProviderType::OpenAi))
                .is_none());
            assert!(!service
                .config
                .providers
                .contains_key(&AiProviderType::OpenAi));

            // 2. Rotation failure restores prior secret in keyring and memory
            assert!(service
                .set_api_key(AiProviderType::Anthropic, Some("sk-rotated".to_string()))
                .is_err());
            assert_eq!(
                store
                    .secrets
                    .lock()
                    .unwrap()
                    .get(&config::api_key_account(AiProviderType::Anthropic))
                    .map(String::as_str),
                Some("sk-old")
            );
            assert_eq!(
                service.config.providers[&AiProviderType::Anthropic]
                    .api_key
                    .as_deref(),
                Some("sk-old")
            );

            // 3. Deletion failure restores prior secret in keyring and memory
            assert!(service
                .set_api_key(AiProviderType::Anthropic, None)
                .is_err());
            assert_eq!(
                store
                    .secrets
                    .lock()
                    .unwrap()
                    .get(&config::api_key_account(AiProviderType::Anthropic))
                    .map(String::as_str),
                Some("sk-old")
            );
            assert_eq!(
                service.config.providers[&AiProviderType::Anthropic]
                    .api_key
                    .as_deref(),
                Some("sk-old")
            );

            // 4. Overwriting a provider that had a startup key_error cleans up the newly written key
            service.config.key_errors.insert(
                AiProviderType::GoogleGemini,
                "previous keyring read error".to_string(),
            );
            assert!(service
                .set_api_key(
                    AiProviderType::GoogleGemini,
                    Some("sk-orphaned".to_string())
                )
                .is_err());
            assert!(store
                .secrets
                .lock()
                .unwrap()
                .get(&config::api_key_account(AiProviderType::GoogleGemini))
                .is_none());
        }

        #[tokio::test]
        async fn availability_checks_do_not_reload_unloaded_local_model() {
            let _policy = no_policy();
            let models = tempfile::tempdir().unwrap();
            // Fake GGUF bytes: if any availability probe triggered ensure_local_model_loaded,
            // GgufEngine::load would fail and transition status to Error.
            write_model(models.path(), "ready-model", true);
            let (mut service, _cfg) = service_with_models(models.path().to_path_buf());
            service.config.active_provider = Some(AiProviderType::LocalInference);
            service.config.task_routes.insert(
                AiTaskTier::CodeReview,
                AiTaskRoute {
                    provider: AiProviderType::LocalInference,
                    model: Some("ignored-override".to_string()),
                },
            );

            assert!(service.has_available_provider().await);
            assert!(
                service
                    .has_available_provider_for_tier(AiTaskTier::CodeReview)
                    .await
            );
            assert!(service.unavailable_reason().await.is_none());
            assert!(service
                .unavailable_reason_for_tier(AiTaskTier::CodeReview)
                .await
                .is_none());
            let tier_badge = service
                .active_route_info(Some(AiTaskTier::CodeReview))
                .await
                .expect("downloaded local model badge");
            assert_eq!(tier_badge.provider_type, AiProviderType::LocalInference);
            assert!(tier_badge.is_local);
            assert_eq!(tier_badge.model, "Test Model");

            // Auto-fallback (active_provider = None) with a cloud provider also configured
            // must still report LocalInference (is_local: true) without loading the GGUF model.
            service.config.active_provider = None;
            set_key(&mut service, AiProviderType::Anthropic, "test-key");
            let auto_badge = service
                .active_route_info(None)
                .await
                .expect("auto local model badge");
            assert_eq!(auto_badge.provider_type, AiProviderType::LocalInference);
            assert!(auto_badge.is_local);
            assert_eq!(auto_badge.model, "Test Model");

            assert_eq!(
                service.get_local_model_status().await,
                providers::LocalModelStatus::Unloaded
            );
        }

        #[tokio::test]
        async fn run_while_local_model_not_loading_rejects_concurrent_load() {
            let dir = tempfile::tempdir().unwrap();
            let service = test_service(&dir);

            assert!(service.local_provider.try_start_loading().await);
            let err = service
                .run_while_local_model_not_loading(|| Ok(()))
                .await
                .unwrap_err();
            assert!(err.contains("loading"), "{err}");

            service.unload_local_model().await;
            assert!(
                service
                    .run_while_local_model_not_loading(|| Ok(42))
                    .await
                    .unwrap()
                    == 42
            );
        }

        #[tokio::test]
        async fn resolve_ledger_model_name_ignores_override_for_local_inference() {
            let dir = tempfile::tempdir().unwrap();
            let service = test_service(&dir);

            assert_eq!(
                service
                    .resolve_ledger_model_name(
                        AiProviderType::LocalInference,
                        Some("stale-cloud-model"),
                    )
                    .await,
                AiProviderType::LocalInference.default_model()
            );
            assert_eq!(
                service
                    .resolve_ledger_model_name(AiProviderType::Anthropic, Some("claude-sonnet-4-6"))
                    .await,
                "claude-sonnet-4-6"
            );
        }

        #[test]
        fn has_provider_selected_for_tier_tracks_task_routes_and_global_provider() {
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(MemorySecretStore::default());
            let mut service = store_service(&dir, &store);
            assert!(!service.has_provider_selected_for_tier(AiTaskTier::FastText));

            service
                .set_task_route(
                    AiTaskTier::FastText,
                    Some(AiTaskRoute {
                        provider: AiProviderType::LocalInference,
                        model: None,
                    }),
                )
                .unwrap();
            assert!(service.has_provider_selected_for_tier(AiTaskTier::FastText));
            assert!(!service.has_provider_selected_for_tier(AiTaskTier::ReasoningMerge));

            service.set_active_provider(AiProviderType::OpenAi).unwrap();
            assert!(service.has_provider_selected_for_tier(AiTaskTier::ReasoningMerge));
        }
    }
}
