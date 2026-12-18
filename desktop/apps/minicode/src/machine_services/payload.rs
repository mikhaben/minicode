use minicode_connection::fake_service::contract::{
    Bundle, preview_attaches_only, release_updates_on_connect,
};

use super::{PREVIEW_PRODUCT, PRODUCT, RELEASE_PRODUCT, local_host};

#[test]
fn the_preview_factory_attaches_only_and_mutates_only_on_explicit_actions() {
    assert_eq!(PRODUCT, PREVIEW_PRODUCT);
    let base = tempfile::tempdir().expect("a temp tree");
    preview_attaches_only(
        base.path(),
        Bundle {
            app: "Minicode Native",
            executable: "minicode-native",
        },
        &|paths, exe, env, tools, handle| local_host(paths, exe, env, PRODUCT, tools, handle),
    );
}

#[test]
fn the_release_factory_keeps_updating_a_running_older_service() {
    let base = tempfile::tempdir().expect("a temp tree");
    release_updates_on_connect(
        base.path(),
        Bundle {
            app: "Minicode",
            executable: "minicode",
        },
        &|paths, exe, env, tools, handle| {
            local_host(paths, exe, env, RELEASE_PRODUCT, tools, handle)
        },
    );
}

#[test]
fn packaged_product_names_keep_previews_attach_only() {
    use minicode_connection::local::LocalPolicy;
    for (product, expected) in [
        ("Minicode Native", LocalPolicy::AttachOnly),
        ("Minicode", LocalPolicy::InstallOnConnect),
    ] {
        assert_eq!(
            LocalPolicy::for_product(product, PREVIEW_PRODUCT, LocalPolicy::InstallOnConnect),
            expected,
            "{product}"
        );
    }
    assert_eq!(RELEASE_PRODUCT, "Minicode");
    assert_eq!(
        minicode_app_client::rules::labels::app_label("minicode"),
        RELEASE_PRODUCT
    );
}
