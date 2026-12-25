//! Standalone Custos Core service: one semantic space, YAML skills, no database.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::middleware::from_fn_with_state;
use custos_core::blob::{BlobStore, LocalBlobStore};
use custos_core::ports::{EnvProvider, SkillCatalog};
use custos_core::standalone::{
    NoopAudit, StandaloneConfig, auth::inject_local_principal, catalog::FileSkillCatalog,
    env::ConfigEnv,
};
use custos_core::{CoreState, router};

const REAPER_INTERVAL: Duration = Duration::from_secs(30 * 60);

fn init_tracing(level: &str, format: &str) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(level));
    if format == "json" {
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .json()
            .init();
    } else {
        tracing_subscriber::fmt().with_env_filter(filter).init();
    }
}

fn spawn_reaper(state: CoreState) {
    tokio::spawn(async move {
        loop {
            match state.reap().await {
                Ok(outcome) if outcome.stopped > 0 || outcome.removed > 0 || outcome.failed > 0 => {
                    tracing::info!(?outcome, "reaper tick complete");
                }
                Ok(_) => {}
                Err(err) => tracing::error!(error = %err, "reaper tick failed"),
            }
            tokio::time::sleep(REAPER_INTERVAL).await;
        }
    });
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config_path = std::env::var("CUSTOS_CONFIG")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| "config.yaml".into());
    let config = Arc::new(StandaloneConfig::load(&config_path)?);
    init_tracing(&config.core.logging.level, &config.core.logging.format);

    let blob: Arc<dyn BlobStore> =
        Arc::new(LocalBlobStore::new(config.core.storage.local_root.clone()));
    let catalog: Arc<dyn SkillCatalog> = Arc::new(FileSkillCatalog::new(&config, blob.clone()));
    let env: Arc<dyn EnvProvider> = Arc::new(ConfigEnv {
        values: config.env.clone(),
    });
    let audit = Arc::new(NoopAudit);
    let core = CoreState::with_microsandbox(config.core.clone(), catalog, env, audit, blob);
    spawn_reaper(core.clone());

    let app = Router::new()
        .merge(custos_core::docs::router_with(
            custos_core::docs::GuideVars::from_standalone(&config),
            custos_core::docs::GuideVars::new(),
        ))
        .merge(
            router::routes_with_limits(&config.core.server)
                .with_state(core)
                .layer(from_fn_with_state(config.clone(), inject_local_principal)),
        );
    let listener = tokio::net::TcpListener::bind(config.core.server.bind).await?;
    tracing::info!(
        bind = %config.core.server.bind,
        space = %config.skill_space_id,
        skills_dir = %config.skills_dir.display(),
        "custos-core listening"
    );
    axum::serve(listener, app).await?;
    Ok(())
}
