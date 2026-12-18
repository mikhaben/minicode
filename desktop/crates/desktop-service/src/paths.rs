use crate::Namespace;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct LifecyclePaths {
    pub namespace: Namespace,
    pub data_dir: PathBuf,
    pub retired_intent: PathBuf,
}

impl LifecyclePaths {
    pub fn new(namespace: Namespace, data_dir: PathBuf, retired_intent: PathBuf) -> Self {
        Self {
            namespace,
            data_dir,
            retired_intent,
        }
    }
}

pub fn retired_intent(data_home: &Path) -> PathBuf {
    data_home.join("com.minicode.desktop/host-intent.json")
}
