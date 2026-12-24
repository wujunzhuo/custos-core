//! Plain environment values loaded from the standalone config file.

use std::collections::HashMap;

use async_trait::async_trait;

use crate::error::Result;
use crate::ports::{EnvProvider, ResolvedEnv};

#[derive(Clone)]
pub struct ConfigEnv {
    pub values: HashMap<String, String>,
}

#[async_trait]
impl EnvProvider for ConfigEnv {
    async fn resolve_all(&self, _space_id: &str) -> Result<ResolvedEnv> {
        Ok(ResolvedEnv {
            values: self.values.clone(),
            // Standalone config values are server-side credentials. Mark them
            // all sensitive so execution output, audit records and file reads
            // apply the same redaction policy as host-provided secrets.
            sensitive: self.values.values().cloned().collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use crate::ports::EnvProvider;

    use super::ConfigEnv;

    #[tokio::test]
    async fn configured_values_are_marked_sensitive() {
        let env = ConfigEnv {
            values: HashMap::from([
                ("API_TOKEN".into(), "secret-token-value".into()),
                ("PUBLIC_SETTING".into(), "visible-but-configured".into()),
            ]),
        };

        let resolved = env.resolve_all("space").await.unwrap();
        assert_eq!(resolved.values.len(), 2);
        assert!(
            resolved
                .sensitive
                .contains(&"secret-token-value".to_string())
        );
        assert!(
            resolved
                .sensitive
                .contains(&"visible-but-configured".to_string())
        );
    }
}
