use std::io::{Cursor, Write};

use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::error::{AppError, Result};
use crate::model::SkillSpace;

pub type BundleWriter = ZipWriter<Cursor<Vec<u8>>>;

/// Limits keep generated MCP server names and environment variable names well
/// inside client-side identifier limits even for the longest space names.
const SLUG_MAX_CHARS: usize = 30;
const ID_SUFFIX_CHARS: usize = 6;

/// MCP identity embedded into an exported skill. It is derived from the
/// skill_space so skills from different spaces can be loaded side by side
/// without overwriting each other's MCP server config or key variable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundleIdentity {
    pub server_name: String,
    pub key_env: String,
    pub setup_file: String,
    pub config_dir: String,
}

impl BundleIdentity {
    /// `prefix` is derived from the configured service domain (or `custos`
    /// when there is none). `duplicate` means another space normalizes to the
    /// same slug; a short space-id hash then keeps the identities distinct.
    pub fn new(space_name: &str, space_id: &str, duplicate: bool, prefix: &str) -> Self {
        let slug = crate::service::slugify(space_name, SLUG_MAX_CHARS);
        let slug = if slug.is_empty() {
            // A UUIDv7 prefix is just the creation timestamp; hash the whole id
            // instead so the fallback is stable and not time-correlated.
            id_fingerprint(space_id, 16)
        } else {
            slug
        };
        let id_part = id_fingerprint(space_id, ID_SUFFIX_CHARS);
        let server_name = if duplicate {
            format!("{prefix}-{slug}-{id_part}")
        } else {
            format!("{prefix}-{slug}")
        };
        let key_prefix = prefix.to_uppercase().replace('-', "_");
        let key_slug = slug.to_uppercase().replace('-', "_");
        let key_env = if duplicate {
            format!("{key_prefix}_MCP_KEY_{key_slug}_{}", id_part.to_uppercase())
        } else {
            format!("{key_prefix}_MCP_KEY_{key_slug}")
        };
        let setup_file = format!("{}-SETUP.txt", prefix.to_uppercase());
        Self {
            server_name,
            key_env,
            setup_file,
            config_dir: prefix.to_string(),
        }
    }

    pub fn from_spaces(spaces: &[SkillSpace], space_id: &str, prefix: &str) -> Result<Self> {
        let current = spaces
            .iter()
            .find(|space| space.id == space_id)
            .ok_or_else(|| AppError::internal("skill_space not found for skill export"))?;
        let slug = crate::service::slugify(&current.name, SLUG_MAX_CHARS);
        let duplicate = spaces
            .iter()
            .filter(|space| crate::service::slugify(&space.name, SLUG_MAX_CHARS) == slug)
            .count()
            > 1;
        Ok(Self::new(&current.name, space_id, duplicate, prefix))
    }
}

/// Deterministic, well-distributed suffix derived from the complete space id.
/// UUIDv7 leading characters only encode the creation timestamp, so taking a
/// raw prefix would collide for same-name spaces created close together.
fn id_fingerprint(space_id: &str, chars: usize) -> String {
    let digest = Sha256::digest(space_id.as_bytes());
    hex::encode(&digest[..chars / 2])
}

pub fn build_bootstrap_bundle(
    service_url: &str,
    space_id: &str,
    identity: &BundleIdentity,
    service_name: &str,
) -> Result<Vec<u8>> {
    let bundle_name = format!("{}-bootstrap", identity.server_name);
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let markdown = bootstrap_markdown(&bundle_name, identity, service_name);
    write_file(
        &mut writer,
        options,
        format!("{bundle_name}/SKILL.md"),
        markdown.as_bytes(),
    )?;
    let setup = bootstrap_setup_note(service_url, space_id, identity, &bundle_name, service_name);
    write_file(
        &mut writer,
        options,
        format!("{bundle_name}/{}", identity.setup_file),
        setup.as_bytes(),
    )?;
    let cursor = writer.finish().map_err(AppError::internal)?;
    Ok(cursor.into_inner())
}

fn bootstrap_markdown(bundle_name: &str, identity: &BundleIdentity, service_name: &str) -> String {
    let name = serde_json::to_string(bundle_name).unwrap_or_else(|_| "\"\"".into());
    let server_name = &identity.server_name;
    let description = serde_json::to_string(&format!(
        "Use this skill FIRST for any task that might be served by the managed Skills published for space `{server_name}` on {service_name}: reports, documents, spreadsheets, data analysis, code execution, internal API or service tasks, or any request that mentions a Skill or an organization workflow. It is the mandatory entry point for discovering the current Skill catalog with `list_skills` and loading the matching Skill's prompt, outline, output schema and resources through MCP. Do not assume you know which Skills exist from memory; they change over time. Skip only when the request is clearly unrelated to any published Skill."
    ))
    .unwrap_or_else(|_| "\"\"".into());
    format!(
        "---\nname: {name}\ndescription: {description}\n---\n\n# Custos Skills Bootstrap\n\n\
This is a generic bootstrap for the {service_name} MCP server `{server_name}`. It does not contain any individual Skill prompt; published Skills and their current configuration are fetched through MCP when a task needs them.\n\n\
## When to use this skill\n\n\
Read it at the start of any task that might match a published Skill, even if the user does not name one. If the user asks for a report, document, spreadsheet, data analysis, code execution, an internal service/API task, or says \"use our Skill\" / \"follow our workflow\", treat discovery as mandatory. `list_skills` is cheap and read-only; when in doubt, call it first. If no Skill matches, continue normally.\n\n\
## Required workflow\n\n\
1. At the start of a new turn, or when the cached catalog is older than 15 minutes, call `get_space_version` on `{server_name}`. If the version differs from the cached version or no cache exists, call `list_skills` to refresh the catalog; otherwise reuse the cached list. Soft-deleted Skills disappear from the refreshed list and advance the version.\n\
2. For a task that may match a managed Skill, select only one whose name/description matches and call `get_skill_info` when there is no cached info or its `updated_at` changed. `get_skill_info` returns the Skill's current `updated_at` together with the prompt, outline, output schema, and required environment variable names.\n\
3. Follow the returned `system_prompt_snippet`, `outline`, `output_schema`, and `required_env_var` requirements. Do not rely on cached info whose `updated_at` differs from the latest one returned by `get_skill_info`.\n\
4. Use `read_skill_resource` to inspect static resource content when needed; calling `run_code` with the selected `skill_id` syncs that Skill's resources into `$HOME/resources/<skill_id>/...` automatically.\n\
5. Call `run_code` with the selected `skill_id` when code execution is needed. Pass the returned `session_id` on later `run_code` calls to reuse the sandbox; a sandbox idle for 15 minutes stops to release memory and resumes with state intact until its TTL expires. Sandboxes are capped per principal and per space (5 and 50, including stopped ones); the least recently used sandbox can be reclaimed before TTL, so persist important output to your own external blob storage. User-uploaded files live in `$HOME/uploads` and generated outputs belong in `$HOME/outputs`; these directories survive sandbox recreation but are temporary and may be automatically deleted after inactivity, so remind the user to download and back up important results.\n\
6. Use `read_sandbox_file` with the `session_id` to deliver generated files. Call `delete_session_sandbox` only when the user explicitly asks to reset the environment.\n\
7. Never request, print, or expose sandbox secrets or environment values. If the service rejects access or execution, stop and explain the denial.\n\n\
The list of Skills can change without reinstalling this bootstrap; always discover current Skills through MCP. Changes are infrequent: a cache scoped to one turn or 15 minutes is safe, and soft deletions are visible as a missing entry or changed `updated_at` on the next refresh.\n"
    )
}

fn bootstrap_setup_note(
    service_url: &str,
    space_id: &str,
    identity: &BundleIdentity,
    bundle_name: &str,
    service_name: &str,
) -> String {
    format!(
        "This folder is a generic Custos bootstrap Skill from {service_name}. It covers every published Skill in the space; it does not need to be re-downloaded when Skills change.\n\
By default, install it at `~/.agents/skills/{bundle_name}/`. If the user explicitly asked for one agent tool only, install it into that tool's skills directory instead; if this is unclear, ask the user to confirm before installing.\n\
When installing for one specific agent tool, use that tool's own skills directory and verify the Skill is visible in that tool's skill list. An MCP connection alone does not register a Skill; a Skill the client cannot see will never be auto-loaded.\n\
\n\
MCP server: `{server}` at `{mcp_url}`.\n\
Fetch that tool's MCP client configuration with an authenticated `csk_` key:\n\
  GET {service_url}/api/space/{space_id}/mcp-config?agent=<agent>\n\
Merge only its entry into the tool's existing MCP configuration; keep other server entries. Do not write the key into the configuration unless the user explicitly asks for a tool that has no environment-variable support.\n\
\n\
The consumer key is not part of this skill. It starts with `csk_` followed by 32 lowercase hexadecimal characters. Set `{key_env}` securely in the environment before starting the agent. You may ask the user whether to add the environment variable to ~/.zshrc or ~/.bashrc; only do so with explicit permission, never print the value, and protect the file.\n\
\n\
After connecting, the agent checks `get_space_version`, discovers current Skills via MCP `list_skills`, and loads details with `get_skill_info`.\n",
        service_name = service_name,
        bundle_name = bundle_name,
        server = identity.server_name,
        mcp_url = mcp_url(service_url, space_id),
        service_url = service_url.trim_end_matches('/'),
        space_id = space_id,
        key_env = identity.key_env,
    )
}

fn write_file(
    writer: &mut BundleWriter,
    options: SimpleFileOptions,
    name: impl AsRef<str>,
    content: &[u8],
) -> Result<()> {
    writer
        .start_file(name.as_ref(), options)
        .map_err(AppError::internal)?;
    writer.write_all(content).map_err(AppError::internal)?;
    Ok(())
}

pub(crate) fn mcp_url(service_url: &str, space_id: &str) -> String {
    format!("{}/mcp/{}", service_url.trim_end_matches('/'), space_id)
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read};

    use super::BundleIdentity;

    fn test_identity() -> BundleIdentity {
        BundleIdentity::new("ops", "abcdef0123456789", false, "custos")
    }

    #[test]
    fn bundle_identity_is_space_scoped_and_length_bounded() {
        let normal = BundleIdentity::new("VivGrid Ops", "0123456789abcdef", false, "custos");
        assert_eq!(normal.server_name, "custos-vivgrid-ops");
        assert_eq!(normal.key_env, "CUSTOS_MCP_KEY_VIVGRID_OPS");
        assert_eq!(normal.setup_file, "CUSTOS-SETUP.txt");

        let long = BundleIdentity::new(
            "一个非常非常长的空间名称 with lots of words that should be truncated",
            "0123456789abcdef",
            false,
            "custos",
        );
        assert!(long.server_name.chars().count() <= 45);
        assert!(long.key_env.chars().count() <= 55);

        let duplicate = BundleIdentity::new("VivGrid Ops", "0123456789abcdef", true, "custos");
        assert_eq!(duplicate.server_name, "custos-vivgrid-ops-9f9f51");
        assert_eq!(duplicate.key_env, "CUSTOS_MCP_KEY_VIVGRID_OPS_9F9F51");
        assert_ne!(normal.server_name, duplicate.server_name);

        let unicode = BundleIdentity::new("造 纸", "0123456789abcdef", false, "custos");
        assert_eq!(unicode.server_name, "custos-9f9f5111f7b27a78");

        let domain = BundleIdentity::new("vivgrid", "0123456789abcdef", false, "skill-vivgrid");
        assert_eq!(domain.server_name, "skill-vivgrid-vivgrid");
        assert_eq!(domain.key_env, "SKILL_VIVGRID_MCP_KEY_VIVGRID");
        assert_eq!(domain.setup_file, "SKILL-VIVGRID-SETUP.txt");
        assert_eq!(domain.config_dir, "skill-vivgrid");

        let first = BundleIdentity::new("ops", "01a234ec00017556b122d0efc184a11a", true, "custos");
        let second = BundleIdentity::new("ops", "01a234ec00027556b122d0efc184a11a", true, "custos");
        assert_ne!(first.server_name, second.server_name);
        assert_ne!(first.key_env, second.key_env);
    }

    #[test]
    fn bootstrap_bundle_is_generic_and_references_discovery_workflow() {
        use super::build_bootstrap_bundle;

        let identity = test_identity();
        let bytes = build_bootstrap_bundle(
            "https://custos.example",
            "space-1",
            &identity,
            "custos.example",
        )
        .unwrap();
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let markdown = {
            let mut text = String::new();
            archive
                .by_name("custos-ops-bootstrap/SKILL.md")
                .unwrap()
                .read_to_string(&mut text)
                .unwrap();
            text
        };
        assert!(markdown.starts_with("---\nname: \"custos-ops-bootstrap\"\ndescription: "));
        assert!(markdown.contains("Use this skill FIRST"));
        assert!(markdown.contains("When to use this skill"));
        assert!(markdown.contains("15 minutes"));
        assert!(markdown.contains("Soft-deleted"));
        assert!(markdown.contains("get_space_version"));
        assert!(markdown.contains("list_skills"));
        assert!(markdown.contains("get_skill_info"));
        assert!(!markdown.contains("get_skill_updated_at"));
        assert!(markdown.contains("read_skill_resource"));
        assert!(markdown.contains("run_code"));
        assert!(markdown.contains("session_id"));
        assert!(!markdown.contains("get-image-form-wardrobe"));
        let mut setup = String::new();
        archive
            .by_name("custos-ops-bootstrap/CUSTOS-SETUP.txt")
            .unwrap()
            .read_to_string(&mut setup)
            .unwrap();
        assert!(setup.contains("/api/space/space-1/mcp-config?agent="));
        assert!(setup.contains(&identity.key_env));
        assert!(setup.contains("does not need to be re-downloaded"));
        assert!(setup.contains("that tool's own skills directory"));
    }
}
