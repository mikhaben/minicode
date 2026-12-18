use std::path::Path;

use super::*;

fn env_in(home: &Path, extra: &[(&str, &str)]) -> EnvMap {
    let mut env = EnvMap::default();
    env.0.insert("HOME".into(), home.as_os_str().to_owned());
    for (name, value) in extra {
        env.0.insert((*name).into(), (*value).into());
    }
    env
}

fn value<'a>(env: &'a EnvMap, name: &str) -> Option<&'a str> {
    env.0.get(OsStr::new(name)).and_then(|value| value.to_str())
}

const FOREIGN: [(&str, &str); 3] = [
    ("GEMINI_API_KEY", "machine-key"),
    ("GOOGLE_APPLICATION_CREDENTIALS", "/elsewhere/adc.json"),
    ("ANTIGRAVITY_APP_DATA_DIR", "somewhere-else"),
];

#[tokio::test]
async fn data_folder_uses_native_antigravity_cli_directory() {
    let temp = tempfile::tempdir().unwrap();
    assert_eq!(
        data_folder(&EnvMap::default(), temp.path()),
        temp.path().join(".gemini").join("antigravity-cli")
    );
}

#[tokio::test]
async fn google_login_runs_agy_acp_in_native_folder_without_forcing_file_tokens() {
    let temp = tempfile::tempdir().unwrap();
    let folder = data_folder(&EnvMap::default(), temp.path());
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(TOKEN_FILE), "{}").unwrap();
    let launch = launch(&env_in(temp.path(), &[])).await.unwrap();
    assert_eq!(launch.login, Login::Google);
    assert_eq!(launch.args, ["acp"]);
    assert_eq!(launch.app_dir, DEFAULT_APP_DIR);
    assert_eq!(value(&launch.env, FILE_TOKENS), None);
    assert_eq!(value(&launch.env, NO_AUTO_UPDATE), Some("true"));
}

#[tokio::test]
async fn an_active_gemini_key_is_the_only_key_agy_sees() {
    let temp = tempfile::tempdir().unwrap();
    let folder = data_folder(&EnvMap::default(), temp.path());
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(KEY_FILE), "AIza-minicode\n").unwrap();
    let launch = launch(&env_in(temp.path(), &FOREIGN)).await.unwrap();
    assert_eq!(launch.login, Login::ApiKey);
    assert_eq!(launch.args, ["acp"]);
    assert_eq!(launch.app_dir, DEFAULT_APP_DIR);
    assert_eq!(value(&launch.env, API_KEY), Some("AIza-minicode"));
    assert_eq!(value(&launch.env, FILE_TOKENS), Some("true"));
    assert_eq!(value(&launch.env, NO_AUTO_UPDATE), Some("true"));
    assert_eq!(value(&launch.env, REMOTE_SHELL), Some(LOCAL_REMOTE_SHELL));
    assert_eq!(value(&launch.env, "GOOGLE_APPLICATION_CREDENTIALS"), None);
    assert_eq!(value(&launch.env, "ANTIGRAVITY_APP_DATA_DIR"), None);
}

#[test]
fn a_private_home_keeps_agys_login_inside_it() {
    let home = Path::new("/staged/home");
    let env = private_home_env(&env_in(Path::new("/real/home"), &FOREIGN), home);
    assert_eq!(value(&env, "HOME"), Some("/staged/home"));
    assert_eq!(value(&env, FILE_TOKENS), Some("true"));
    for (name, _) in FOREIGN {
        assert_eq!(value(&env, name), None);
    }
    assert_eq!(
        private_home_login(home),
        Path::new("/staged/home/.gemini/antigravity-cli/antigravity-oauth-token")
    );
}
