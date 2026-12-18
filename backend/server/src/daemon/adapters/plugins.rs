use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;

use minicode_harness::binaries::scrubbed_environment;
use minicode_kernel::GuardConfig;
use minicode_platform::process::LoginEnvironment;
use minicode_plugins::{CommandEnvironment, CommandPlace};

pub(crate) struct PluginCommands {
    login: Arc<LoginEnvironment>,
    native_place: Vec<&'static str>,
    guard: GuardConfig,
    user_umask: u32,
}

impl PluginCommands {
    pub(crate) fn new(
        login: Arc<LoginEnvironment>,
        native_place: Vec<&'static str>,
        guard: GuardConfig,
        user_umask: u32,
    ) -> PluginCommands {
        PluginCommands {
            login,
            native_place,
            guard,
            user_umask,
        }
    }
}

impl CommandEnvironment for PluginCommands {
    fn place(&self) -> BoxFuture<'_, CommandPlace> {
        async move {
            CommandPlace {
                env: scrubbed_environment(&self.login.get().await, &self.native_place),
                guard: Some(self.guard.clone()),
                user_umask: self.user_umask,
            }
        }
        .boxed()
    }
}
