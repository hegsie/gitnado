//! Model registry for locally available GGUF models
//!
//! Contains the curated list of models available for download and local inference.

use serde::{Deserialize, Serialize};

use super::system_detect::SystemCapabilities;

/// Model quality/size tier
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelTier {
    /// Small models (~1B params) for systems with >= 8GB RAM
    UltraLight,
    /// Medium models (~3-4B params) for systems with >= 16GB RAM and capable GPU
    Standard,
    /// Large coding/reasoning models (~7-8B params) for systems with >= 32GB RAM and >= 8GB VRAM / Unified Memory
    Pro,
    /// System does not meet minimum requirements
    None,
}

/// A known model entry in the registry
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelEntry {
    pub id: String,
    pub display_name: String,
    pub hf_repo: String,
    pub hf_filename: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub min_ram_bytes: u64,
    pub tier: ModelTier,
    pub architecture: String,
    pub context_length: u32,
}

impl ModelEntry {
    /// Returns the SHA-256 checksum if it is a valid 64-character hex string.
    pub fn sha256_checksum(&self) -> Option<&str> {
        if self.sha256.len() == 64 && self.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
            Some(&self.sha256)
        } else {
            None
        }
    }
}

const GB: u64 = 1_073_741_824;

/// Curated model IDs in the default local registry
pub const MODEL_REGISTRY: &[&str] = &[
    "gemma-3-1b-q4km",
    "llama-3.2-1b-q4km",
    "qwen-3-4b-q4km",
    "gemma-4-e2b-q4km",
    "gemma-3-4b-q4km",
    "phi-4-mini-q4km",
    "qwen-3.5-9b-q4km",
    "qwen-2.5-coder-7b-q4km",
    "qwen-2.5-coder-14b-q4km",
];

/// Registry of known local AI models
pub struct ModelRegistry {
    models: Vec<ModelEntry>,
}

impl Default for ModelRegistry {
    fn default() -> Self {
        Self {
            models: vec![
                ModelEntry {
                    id: "gemma-3-1b-q4km".to_string(),
                    display_name: "Gemma 3 1B (Q4_K_M)".to_string(),
                    hf_repo: "unsloth/gemma-3-1b-it-GGUF".to_string(),
                    hf_filename: "gemma-3-1b-it-Q4_K_M.gguf".to_string(),
                    sha256: "8270790f3ab69fdfe860b7b64008d9a19986d8df7e407bb018184caa08798ebd"
                        .to_string(),
                    size_bytes: 806_058_272,
                    min_ram_bytes: 8 * GB,
                    tier: ModelTier::UltraLight,
                    architecture: "gemma3".to_string(),
                    context_length: 8192,
                },
                ModelEntry {
                    id: "llama-3.2-1b-q4km".to_string(),
                    display_name: "Llama 3.2 1B (Q4_K_M)".to_string(),
                    hf_repo: "unsloth/Llama-3.2-1B-Instruct-GGUF".to_string(),
                    hf_filename: "Llama-3.2-1B-Instruct-Q4_K_M.gguf".to_string(),
                    sha256: "3f5a22426976ab26cfe84dba63c1d08391717abb1af893e10f1b2968d862dcc1"
                        .to_string(),
                    size_bytes: 750 * 1_048_576,
                    min_ram_bytes: 8 * GB,
                    tier: ModelTier::UltraLight,
                    architecture: "llama".to_string(),
                    context_length: 8192,
                },
                ModelEntry {
                    id: "qwen-3-4b-q4km".to_string(),
                    display_name: "Qwen 3 4B Instruct (Q4_K_M)".to_string(),
                    hf_repo: "unsloth/Qwen3-4B-Instruct-2507-GGUF".to_string(),
                    hf_filename: "Qwen3-4B-Instruct-2507-Q4_K_M.gguf".to_string(),
                    sha256: "3605803b982cb64aead44f6c1b2ae36e3acdb41d8e46c8a94c6533bc4c67e597"
                        .to_string(),
                    size_bytes: 2_497_281_120,
                    min_ram_bytes: 16 * GB,
                    tier: ModelTier::Standard,
                    architecture: "qwen3".to_string(),
                    context_length: 8192,
                },
                ModelEntry {
                    id: "gemma-4-e2b-q4km".to_string(),
                    display_name: "Gemma 4 E2B (Q4_K_M)".to_string(),
                    hf_repo: "unsloth/gemma-4-E2B-it-GGUF".to_string(),
                    hf_filename: "gemma-4-E2B-it-Q4_K_M.gguf".to_string(),
                    sha256: "740185b21d22ceb83a11c3aa62ad5842ef32c70f6096d756bbee85a1e4ec34b8"
                        .to_string(),
                    size_bytes: 3_106_738_272,
                    min_ram_bytes: 16 * GB,
                    tier: ModelTier::Standard,
                    architecture: "gemma4".to_string(),
                    context_length: 8192,
                },
                ModelEntry {
                    id: "gemma-3-4b-q4km".to_string(),
                    display_name: "Gemma 3 4B (Q4_K_M)".to_string(),
                    hf_repo: "unsloth/gemma-3-4b-it-GGUF".to_string(),
                    hf_filename: "gemma-3-4b-it-Q4_K_M.gguf".to_string(),
                    sha256: "04a43a22e8d2003deda5acc262f68ec1005fa76c735a9962a8c77042a74a7d19"
                        .to_string(),
                    size_bytes: 2_500 * 1_048_576,
                    min_ram_bytes: 16 * GB,
                    tier: ModelTier::Standard,
                    architecture: "gemma3".to_string(),
                    context_length: 8192,
                },
                ModelEntry {
                    id: "phi-4-mini-q4km".to_string(),
                    display_name: "Phi-4 Mini 3.8B (Q4_K_M)".to_string(),
                    hf_repo: "unsloth/Phi-4-mini-instruct-GGUF".to_string(),
                    hf_filename: "Phi-4-mini-instruct-Q4_K_M.gguf".to_string(),
                    sha256: "88c00229914083cd112853aab84ed51b87bdf6b9ce42f532d8c85c7c63b1730a"
                        .to_string(),
                    size_bytes: 2_300 * 1_048_576,
                    min_ram_bytes: 16 * GB,
                    tier: ModelTier::Standard,
                    architecture: "phi".to_string(),
                    context_length: 4096,
                },
                ModelEntry {
                    id: "qwen-3.5-9b-q4km".to_string(),
                    display_name: "Qwen 3.5 9B (Q4_K_M)".to_string(),
                    hf_repo: "unsloth/Qwen3.5-9B-GGUF".to_string(),
                    hf_filename: "Qwen3.5-9B-Q4_K_M.gguf".to_string(),
                    sha256: "03b74727a860a56338e042c4420bb3f04b2fec5734175f4cb9fa853daf52b7e8"
                        .to_string(),
                    size_bytes: 5_680_522_464,
                    min_ram_bytes: 32 * GB,
                    tier: ModelTier::Pro,
                    architecture: "qwen35".to_string(),
                    context_length: 8192,
                },
                ModelEntry {
                    id: "qwen-2.5-coder-7b-q4km".to_string(),
                    display_name: "Qwen 2.5 Coder 7B (Q4_K_M)".to_string(),
                    hf_repo: "Qwen/Qwen2.5-Coder-7B-Instruct-GGUF".to_string(),
                    hf_filename: "qwen2.5-coder-7b-instruct-q4_k_m.gguf".to_string(),
                    sha256: "509287f78cb4d4cf6b3843734733b914b2c158e43e22a7f4bf5e963800894d3c"
                        .to_string(),
                    size_bytes: 4_683_073_536,
                    min_ram_bytes: 32 * GB,
                    tier: ModelTier::Pro,
                    architecture: "qwen2".to_string(),
                    context_length: 8192,
                },
                ModelEntry {
                    id: "qwen-2.5-coder-14b-q4km".to_string(),
                    display_name: "Qwen 2.5 Coder 14B Instruct Q4_K_M".to_string(),
                    hf_repo: "Qwen/Qwen2.5-Coder-14B-Instruct-GGUF".to_string(),
                    hf_filename: "qwen2.5-coder-14b-instruct-q4_k_m.gguf".to_string(),
                    sha256: "c1e659736d89ac1065fb495330fb824d94001974a4bfa78e7270e43476a8d940"
                        .to_string(),
                    size_bytes: 8_988_110_272,
                    min_ram_bytes: 32 * GB,
                    tier: ModelTier::Pro,
                    architecture: "qwen2".to_string(),
                    context_length: 8192,
                },
            ],
        }
    }
}

/// Resolve legacy or deduplicated model IDs to their canonical registry ID.
pub fn canonical_model_id(id: &str) -> &str {
    match id {
        "gemma-3-4b-it-q4km" => "gemma-3-4b-q4km",
        other => other,
    }
}

/// Legacy on-disk directory IDs that map to `canonical_id`.
pub fn legacy_model_ids(canonical_id: &str) -> &'static [&'static str] {
    match canonical_id {
        "gemma-3-4b-q4km" => &["gemma-3-4b-it-q4km"],
        _ => &[],
    }
}

impl ModelRegistry {
    /// Get all known models
    pub fn get_all(&self) -> &[ModelEntry] {
        &self.models
    }

    /// Get a model by its ID (accepting legacy aliases)
    pub fn get_by_id(&self, id: &str) -> Option<&ModelEntry> {
        let canonical = canonical_model_id(id);
        self.models.iter().find(|m| m.id == canonical)
    }

    /// Get all models matching a tier
    pub fn get_for_tier(&self, tier: ModelTier) -> Vec<&ModelEntry> {
        self.models.iter().filter(|m| m.tier == tier).collect()
    }

    /// Get the recommended model for the given system capabilities.
    ///
    /// Returns the first model matching the recommended tier, preferring
    /// Gemma or Qwen2 models as the default choice. Returns `None` if the system
    /// doesn't meet minimum requirements.
    ///
    /// If GPU acceleration is not available, caps at UltraLight (1B models)
    /// since larger models are impractically slow on CPU.
    pub fn get_recommended(&self, capabilities: &SystemCapabilities) -> Option<&ModelEntry> {
        let tier = if !capabilities.gpu_acceleration_available
            && matches!(
                capabilities.recommended_tier,
                ModelTier::Standard | ModelTier::Pro
            ) {
            ModelTier::UltraLight
        } else {
            capabilities.recommended_tier
        };

        if tier == ModelTier::None {
            return None;
        }

        let tier_models = self.get_for_tier(tier);

        // Prefer newest Qwen 3/3.5 or Gemma 4 models, falling back to Gemma 3 / Qwen 2
        tier_models
            .iter()
            .find(|m| matches!(m.architecture.as_str(), "qwen35" | "qwen3" | "gemma4"))
            .or_else(|| {
                tier_models
                    .iter()
                    .find(|m| m.architecture == "gemma3" || m.architecture == "qwen2")
            })
            .or(tier_models.first())
            .copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::ai::local::ComputeBackend;

    fn registry() -> ModelRegistry {
        ModelRegistry::default()
    }

    #[test]
    fn test_get_all_returns_known_models() {
        let reg = registry();
        let all = reg.get_all();
        assert_eq!(all.len(), 9);
        assert_eq!(all.len(), MODEL_REGISTRY.len());
    }

    #[test]
    fn test_no_duplicate_ids_or_artifacts() {
        let reg = registry();
        let mut ids = std::collections::HashSet::new();
        let mut files = std::collections::HashSet::new();
        for entry in reg.get_all() {
            assert!(ids.insert(&entry.id), "duplicate model id: {}", entry.id);
            assert!(
                files.insert((&entry.hf_repo, &entry.hf_filename)),
                "duplicate HF artifact: {}/{}",
                entry.hf_repo,
                entry.hf_filename
            );
        }
    }

    #[test]
    fn test_all_curated_entries_have_valid_sha256() {
        let reg = registry();
        for entry in reg.get_all() {
            assert!(
                entry.sha256_checksum().is_some(),
                "Model '{}' is missing a valid 64-hex SHA-256 checksum (got '{}')",
                entry.id,
                entry.sha256
            );
        }
    }

    #[test]
    fn test_get_by_id_found() {
        let reg = registry();
        let entry = reg.get_by_id("gemma-3-1b-q4km");
        assert!(entry.is_some());
        assert_eq!(entry.unwrap().display_name, "Gemma 3 1B (Q4_K_M)");

        let qwen3 = reg.get_by_id("qwen-3-4b-q4km");
        assert!(qwen3.is_some());
        assert_eq!(qwen3.unwrap().tier, ModelTier::Standard);

        let gemma4 = reg.get_by_id("gemma-4-e2b-q4km");
        assert!(gemma4.is_some());
        assert_eq!(gemma4.unwrap().tier, ModelTier::Standard);

        let qwen35 = reg.get_by_id("qwen-3.5-9b-q4km");
        assert!(qwen35.is_some());
        assert_eq!(qwen35.unwrap().tier, ModelTier::Pro);

        let qwen14 = reg.get_by_id("qwen-2.5-coder-14b-q4km");
        assert!(qwen14.is_some());
        assert_eq!(qwen14.unwrap().tier, ModelTier::Pro);

        // Legacy duplicate gemma-3-4b-it-q4km resolves via alias to canonical gemma-3-4b-q4km
        let legacy_alias = reg.get_by_id("gemma-3-4b-it-q4km");
        assert!(legacy_alias.is_some());
        assert_eq!(legacy_alias.unwrap().id, "gemma-3-4b-q4km");
    }

    #[test]
    fn test_get_by_id_not_found() {
        let reg = registry();
        assert!(reg.get_by_id("nonexistent-model").is_none());
    }

    #[test]
    fn test_get_for_tier_ultralight() {
        let reg = registry();
        let models = reg.get_for_tier(ModelTier::UltraLight);
        assert_eq!(models.len(), 2);
        for m in &models {
            assert_eq!(m.tier, ModelTier::UltraLight);
        }
    }

    #[test]
    fn test_get_for_tier_standard() {
        let reg = registry();
        let models = reg.get_for_tier(ModelTier::Standard);
        assert_eq!(models.len(), 4);
        for m in &models {
            assert_eq!(m.tier, ModelTier::Standard);
        }
    }

    #[test]
    fn test_get_for_tier_pro() {
        let reg = registry();
        let models = reg.get_for_tier(ModelTier::Pro);
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].id, "qwen-3.5-9b-q4km");
        assert_eq!(models[1].id, "qwen-2.5-coder-7b-q4km");
        assert_eq!(models[2].id, "qwen-2.5-coder-14b-q4km");
        for m in &models {
            assert_eq!(m.tier, ModelTier::Pro);
        }
    }

    #[test]
    fn test_get_for_tier_none_empty() {
        let reg = registry();
        let models = reg.get_for_tier(ModelTier::None);
        assert!(models.is_empty());
    }

    #[test]
    fn test_get_recommended_pro() {
        let reg = registry();
        let caps = SystemCapabilities {
            total_ram_bytes: 32 * GB,
            available_ram_bytes: 16 * GB,
            gpu_info: None,
            recommended_tier: ModelTier::Pro,
            gpu_acceleration_available: true,
            active_backend: ComputeBackend::Metal,
            supported_backends: vec![ComputeBackend::Metal, ComputeBackend::Cpu],
            npu_info: None,
            unified_memory: true,
        };
        let recommended = reg.get_recommended(&caps);
        assert!(recommended.is_some());
        let model = recommended.unwrap();
        assert_eq!(model.tier, ModelTier::Pro);
        assert_eq!(model.id, "qwen-3.5-9b-q4km");
    }

    #[test]
    fn test_get_recommended_standard() {
        let reg = registry();
        let caps = SystemCapabilities {
            total_ram_bytes: 32 * GB,
            available_ram_bytes: 16 * GB,
            gpu_info: None,
            recommended_tier: ModelTier::Standard,
            gpu_acceleration_available: true,
            active_backend: ComputeBackend::Metal,
            supported_backends: vec![ComputeBackend::Metal, ComputeBackend::Cpu],
            npu_info: None,
            unified_memory: true,
        };
        let recommended = reg.get_recommended(&caps);
        assert!(recommended.is_some());
        let model = recommended.unwrap();
        assert_eq!(model.tier, ModelTier::Standard);
        // Should prefer Qwen 3 4B Instruct
        assert_eq!(model.id, "qwen-3-4b-q4km");
    }

    #[test]
    fn test_get_recommended_ultralight() {
        let reg = registry();
        let caps = SystemCapabilities {
            total_ram_bytes: 8 * GB,
            available_ram_bytes: 4 * GB,
            gpu_info: None,
            recommended_tier: ModelTier::UltraLight,
            gpu_acceleration_available: false,
            active_backend: ComputeBackend::Cpu,
            supported_backends: vec![ComputeBackend::Cpu],
            npu_info: None,
            unified_memory: false,
        };
        let recommended = reg.get_recommended(&caps);
        assert!(recommended.is_some());
        let model = recommended.unwrap();
        assert_eq!(model.tier, ModelTier::UltraLight);
        assert_eq!(model.id, "gemma-3-1b-q4km");
    }

    #[test]
    fn test_get_recommended_none() {
        let reg = registry();
        let caps = SystemCapabilities {
            total_ram_bytes: 4 * GB,
            available_ram_bytes: 2 * GB,
            gpu_info: None,
            recommended_tier: ModelTier::None,
            gpu_acceleration_available: false,
            active_backend: ComputeBackend::Cpu,
            supported_backends: vec![ComputeBackend::Cpu],
            npu_info: None,
            unified_memory: false,
        };
        assert!(reg.get_recommended(&caps).is_none());
    }

    #[test]
    fn test_get_recommended_cpu_only_caps_at_ultralight() {
        let reg = registry();
        // Even though tier says Standard, CPU-only should cap at UltraLight
        let caps = SystemCapabilities {
            total_ram_bytes: 48 * GB,
            available_ram_bytes: 32 * GB,
            gpu_info: None,
            recommended_tier: ModelTier::Standard,
            gpu_acceleration_available: false,
            active_backend: ComputeBackend::Cpu,
            supported_backends: vec![ComputeBackend::Cpu],
            npu_info: None,
            unified_memory: false,
        };
        let recommended = reg.get_recommended(&caps);
        assert!(recommended.is_some());
        let model = recommended.unwrap();
        assert_eq!(model.tier, ModelTier::UltraLight);

        // Pro tier on CPU-only should also cap at UltraLight
        let pro_cpu_caps = SystemCapabilities {
            recommended_tier: ModelTier::Pro,
            ..caps
        };
        let pro_recommended = reg.get_recommended(&pro_cpu_caps).unwrap();
        assert_eq!(pro_recommended.tier, ModelTier::UltraLight);
    }

    #[test]
    fn test_model_entry_serialization() {
        let reg = registry();
        let entry = reg.get_by_id("gemma-3-1b-q4km").unwrap();
        let json = serde_json::to_string(entry).unwrap();
        assert!(json.contains("\"displayName\""));
        assert!(json.contains("\"hfRepo\""));
        assert!(json.contains("\"sizeBytes\""));
        assert!(json.contains("\"contextLength\""));
    }

    #[test]
    fn test_model_tier_serialization() {
        let json = serde_json::to_string(&ModelTier::UltraLight).unwrap();
        assert_eq!(json, "\"ultra_light\"");

        let json = serde_json::to_string(&ModelTier::Standard).unwrap();
        assert_eq!(json, "\"standard\"");

        let json = serde_json::to_string(&ModelTier::Pro).unwrap();
        assert_eq!(json, "\"pro\"");

        let json = serde_json::to_string(&ModelTier::None).unwrap();
        assert_eq!(json, "\"none\"");
    }
}
