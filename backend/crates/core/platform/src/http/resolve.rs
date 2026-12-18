use std::net::IpAddr;

use futures::future::BoxFuture;

use minicode_kernel::error::{BackendError, ErrorCode};

pub trait ResolveHost: Send + Sync {
    fn resolve<'a>(&'a self, host: &'a str) -> BoxFuture<'a, Result<Vec<IpAddr>, BackendError>>;
}

pub struct SystemResolver;

impl ResolveHost for SystemResolver {
    fn resolve<'a>(&'a self, host: &'a str) -> BoxFuture<'a, Result<Vec<IpAddr>, BackendError>> {
        Box::pin(async move {
            if minicode_kernel::testing::test_mode() {
                return Err(BackendError::new(
                    ErrorCode::Unavailable,
                    "host lookup is disabled in MINICODE_TEST; inject a resolver",
                ));
            }
            let addresses = tokio::net::lookup_host((host, 0)).await.map_err(|error| {
                BackendError::new(
                    ErrorCode::Unavailable,
                    format!("looking up {host} failed: {error}"),
                )
                .retryable()
            })?;
            Ok(addresses.map(|address| address.ip()).collect())
        })
    }
}
