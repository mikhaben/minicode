use minicode_platform::fs::{FsError, create_private_file};
use minicode_platform::store::{Immutable, Store, read_immutable};
use std::os::unix::fs::{PermissionsExt, symlink};

const ITEMS: &str = "CREATE TABLE items (name TEXT);";

#[tokio::test]
async fn rh_sqlite_refuses_insecure_existing_files_and_database_links() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("host.db");
    Store::open(
        &db,
        &[minicode_platform::store::ModuleSchema {
            id: "items",
            schema: ITEMS,
            migrations: &[],
        }],
    )
    .unwrap()
    .close()
    .await
    .unwrap();
    let original = std::fs::read(&db).unwrap();
    std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(matches!(
        Store::open(
            &db,
            &[minicode_platform::store::ModuleSchema {
                id: "items",
                schema: ITEMS,
                migrations: &[]
            }]
        ),
        Err(minicode_platform::store::StoreError::UnsafeFile(
            FsError::InsecurePermissions { .. }
        ))
    ));
    assert!(read_immutable(&db, |_| Ok(())).is_err());
    assert_eq!(std::fs::read(&db).unwrap(), original);
    assert_eq!(
        std::fs::metadata(&db).unwrap().permissions().mode() & 0o777,
        0o644
    );
    std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o600)).unwrap();
    let alias = root.path().join("alias.db");
    symlink(&db, &alias).unwrap();
    assert!(matches!(
        Store::open(
            &alias,
            &[minicode_platform::store::ModuleSchema {
                id: "items",
                schema: ITEMS,
                migrations: &[]
            }]
        ),
        Err(minicode_platform::store::StoreError::UnsafeFile(
            FsError::Symlink { .. }
        ))
    ));
    assert!(read_immutable(&alias, |_| Ok(())).is_err());
    assert!(matches!(
        read_immutable(&db, |_| Ok(())).unwrap(),
        Immutable::Minicode(())
    ));
    Store::open(
        &db,
        &[minicode_platform::store::ModuleSchema {
            id: "items",
            schema: ITEMS,
            migrations: &[],
        }],
    )
    .unwrap()
    .close()
    .await
    .unwrap();
    let empty = root.path().join("empty.db");
    create_private_file(&empty).unwrap();
    assert!(matches!(
        read_immutable(&empty, |_| Ok(())).unwrap(),
        Immutable::Empty
    ));
}
