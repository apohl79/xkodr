use std::path::Path;
use std::path::PathBuf;

use xkodr_protocol::openai_models::ModelInfo;
use xkodr_protocol::openai_models::ModelMessages;

use crate::config::ModelsManagerConfig;
use crate::model_info::clear_instruction_messages;
use crate::model_info::with_config_overrides;

pub const BASE_INSTRUCTIONS: &str = include_str!("../prompts/base.md");
const CLAUDE_INSTRUCTIONS: &str = include_str!("../prompts/family_claude.md");

const _: () = assert!(BASE_INSTRUCTIONS.len() <= 4_096);
const _: () = assert!(CLAUDE_INSTRUCTIONS.len() <= 3_072);

/// Resolves instructions from configuration, explicit overrides, catalog metadata, or Xkodr's built-in prompt.
pub fn resolve_instructions(
    mut model: ModelInfo,
    catalog_model: Option<&ModelInfo>,
    config: &ModelsManagerConfig,
    provider_display_name: Option<&str>,
    prompt_override: Option<&str>,
) -> ModelInfo {
    model = with_config_overrides(model, config);
    if config.base_instructions.is_some() {
        return model;
    }

    if let Some(prompt_override) = prompt_override.filter(|prompt| !prompt.trim().is_empty()) {
        model.base_instructions = prompt_override.to_string();
        clear_instruction_messages(&mut model);
        return model;
    }

    if config.model_remote_instructions
        && let Some(catalog_model) =
            catalog_model.filter(|catalog_model| !catalog_model.base_instructions.trim().is_empty())
    {
        apply_catalog_instructions(&mut model, catalog_model);
        return model;
    }

    apply_built_in_instructions(&mut model, provider_display_name);
    model
}

/// Returns the provider-specific file used for a model's explicit prompt override.
pub fn prompt_override_path(xkodr_home: &Path, provider_id: &str, model_id: &str) -> PathBuf {
    xkodr_home
        .join("prompts")
        .join(provider_id)
        .join(format!("{model_id}.md"))
}

/// Loads the first non-empty explicit prompt override for a model.
pub fn load_prompt_override(
    xkodr_home: &Path,
    provider_id: &str,
    model_id: &str,
) -> Option<String> {
    [
        prompt_override_path(xkodr_home, provider_id, model_id),
        xkodr_home.join("prompts").join(format!("{model_id}.md")),
    ]
    .into_iter()
    .find_map(|path| {
        std::fs::read_to_string(path)
            .ok()
            .filter(|contents| !contents.trim().is_empty())
    })
}

/// Removes prompt-specific metadata before it is persisted in the model registry.
pub fn clear_persisted_instructions(model: &mut ModelInfo) {
    model.base_instructions.clear();
    clear_instruction_messages(model);
}

fn apply_catalog_instructions(model: &mut ModelInfo, catalog_model: &ModelInfo) {
    model
        .base_instructions
        .clone_from(&catalog_model.base_instructions);
    replace_instruction_messages(model, catalog_model.model_messages.as_ref());
}

fn apply_built_in_instructions(model: &mut ModelInfo, provider_display_name: Option<&str>) {
    let template = built_in_template(&model.slug, provider_display_name);
    model.base_instructions = template;
    replace_instruction_messages(
        model,
        Some(&ModelMessages {
            instructions_template: None,
            approvals: None,
            permissions: None,
        }),
    );
}

fn built_in_template(slug: &str, provider_display_name: Option<&str>) -> String {
    let base = if slug.starts_with("claude-") {
        format!("{BASE_INSTRUCTIONS}\n{CLAUDE_INSTRUCTIONS}")
    } else {
        BASE_INSTRUCTIONS.to_string()
    };
    let Some(provider_display_name) = provider_display_name.filter(|name| !name.trim().is_empty())
    else {
        return base;
    };

    format!("{base}\n\n# Model identity\nYou are running as {slug} from {provider_display_name}.")
}

fn replace_instruction_messages(model: &mut ModelInfo, instructions: Option<&ModelMessages>) {
    let (approvals, permissions) = model
        .model_messages
        .take()
        .map(|messages| (messages.approvals, messages.permissions))
        .unwrap_or((None, None));
    let instructions_template =
        instructions.and_then(|messages| messages.instructions_template.clone());

    if instructions_template.is_some() || approvals.is_some() || permissions.is_some() {
        model.model_messages = Some(ModelMessages {
            instructions_template,
            approvals,
            permissions,
        });
    }
}
