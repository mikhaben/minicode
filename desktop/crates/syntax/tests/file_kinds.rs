use minicode_syntax::editor::{categories, language_for_path};

fn highlighted(path: &str, grammar: &str, source: &str) {
    let language = language_for_path(path).unwrap_or_else(|| panic!("{path} has a grammar"));
    assert_eq!(language.grammar(), grammar, "{path}");
    assert!(
        !categories(language, source).is_empty(),
        "{path} is highlighted"
    );
}

#[test]
fn typescript_module_extensions_are_highlighted() {
    for path in ["main.mts", "main.cts"] {
        highlighted(path, "typescript", "const value: number = 1;");
    }
}

#[test]
fn cargo_lock_uses_toml() {
    highlighted("Cargo.lock", "toml", "version = 4\n");
}

#[test]
fn makefile_names_and_extensions_are_highlighted() {
    for path in ["Makefile", "GNUmakefile", "build.mk", "build.mak"] {
        highlighted(path, "make", "# Build\nall:\n\techo done\n");
    }
}

#[test]
fn nix_files_are_highlighted() {
    highlighted("flake.nix", "nix", "let value = true; in value");
}

#[test]
fn luau_files_are_highlighted() {
    highlighted("app.luau", "luau", "local value: number = 1");
}

#[test]
fn zig_files_are_highlighted() {
    highlighted("main.zig", "zig", "const value: u32 = 1;");
}

#[test]
fn dotenv_keys_are_highlighted() {
    for path in [".env", ".env.local"] {
        highlighted(path, "dotenv", "HELLO=world\n");
    }
}

#[test]
fn containerfile_uses_the_docker_grammar() {
    highlighted("Containerfile", "docker", "FROM alpine\n");
}
