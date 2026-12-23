use std::sync::Arc;

use custos_core::blob::{BlobStore, LocalBlobStore};
use custos_core::ports::{EnvProvider, SkillCatalog};
use custos_core::standalone::config::StandaloneConfig;
use custos_core::standalone::{catalog::FileSkillCatalog, env::ConfigEnv};

#[test]
fn example_config_loads_with_single_semantic_space_and_remote_env() {
    let config = StandaloneConfig::load(std::path::Path::new("config.example.yaml")).unwrap();
    assert_eq!(config.skill_space_id, "custos_team");
    assert_eq!(config.skills_dir.to_string_lossy(), "skills");
    assert!(config.env.contains_key("DEMO_API_TOKEN"));
    assert!(config.validate().is_ok());
}

#[tokio::test]
async fn bundled_demo_skills_load_with_resources_and_remote_env_metadata() {
    let config = StandaloneConfig::load(std::path::Path::new("config.example.yaml")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let blob: Arc<dyn BlobStore> = Arc::new(LocalBlobStore::new(dir.path().to_path_buf()));
    let catalog = FileSkillCatalog::new(&config, blob.clone());
    let space = &config.skill_space_id;

    assert!(!catalog.version(space).await.unwrap().is_empty());
    let list = catalog.list(space).await.unwrap();
    assert_eq!(list.len(), 2);
    assert!(list.iter().any(|s| s.skill_id == "centralized-prompt"));
    assert!(list.iter().any(|s| s.skill_id == "remote-code-demo"));

    let demo = catalog
        .get_info(space, "remote-code-demo")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(demo.required_env_var, vec!["DEMO_API_TOKEN"]);
    assert!(demo.system_prompt_snippet.contains("DEMO_API_TOKEN"));
    let resources = catalog.resources(space, "remote-code-demo").await.unwrap();
    assert_eq!(resources.len(), 2);
    for meta in &resources {
        assert!(blob.get(&meta.blob_key).await.unwrap().is_some());
    }

    let env = ConfigEnv {
        values: config.env.clone(),
    };
    let resolved = env.resolve_all(space).await.unwrap();
    assert!(resolved.values.contains_key("DEMO_API_TOKEN"));
}

#[tokio::test]
async fn yaml_skills_reload_dynamically_and_advance_version() {
    let dir = tempfile::tempdir().unwrap();
    let skills_dir = dir.path().join("skills");
    let skill_dir = skills_dir.join("demo-skill");
    std::fs::create_dir_all(&skill_dir).unwrap();
    let manifest = skill_dir.join("skill.yaml");
    std::fs::write(
        &manifest,
        "skill_id: demo-skill\nname: Demo\ndescription: v1\nsystem_prompt_snippet: prompt v1\n",
    )
    .unwrap();

    let config = StandaloneConfig {
        skills_dir: skills_dir.clone(),
        ..StandaloneConfig::default()
    };
    let blob: Arc<dyn BlobStore> = Arc::new(LocalBlobStore::new(dir.path().join("blobs")));
    let catalog = FileSkillCatalog::new(&config, blob);
    let space = &config.skill_space_id;

    let v1 = catalog.version(space).await.unwrap();
    assert_eq!(catalog.list(space).await.unwrap().len(), 1);
    assert_eq!(
        catalog
            .get_info(space, "demo-skill")
            .await
            .unwrap()
            .unwrap()
            .description,
        "v1"
    );

    // Changing YAML content is picked up on the next call, with a new version.
    std::fs::write(
        &manifest,
        "skill_id: demo-skill\nname: Demo\ndescription: v2\nsystem_prompt_snippet: prompt v2\n",
    )
    .unwrap();
    let v2 = catalog.version(space).await.unwrap();
    assert_ne!(v1, v2);
    assert_eq!(
        catalog
            .get_info(space, "demo-skill")
            .await
            .unwrap()
            .unwrap()
            .description,
        "v2"
    );

    // Adding a new skill directory is also picked up dynamically.
    let second = skills_dir.join("second-skill");
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(
        second.join("skill.yaml"),
        "skill_id: second-skill\nname: Second\ndescription: new\n",
    )
    .unwrap();
    assert_eq!(catalog.list(space).await.unwrap().len(), 2);
}
