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
            sensitive: Vec::new(),
        })
    }
}
