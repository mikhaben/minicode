mod minicode {
    mod probe {
        #[test]
        fn a_debug_build_refuses_to_start_without_data_root() {
            let output = std::process::Command::new(env!("CARGO_BIN_EXE_minicode-native"))
                .env_remove(minicode_launch::REAL_DATA_ENV)
                .output()
                .expect("run the minicode binary");
            assert_eq!(output.status.code(), Some(2), "{output:?}");
            assert_eq!(
                String::from_utf8_lossy(&output.stderr).trim(),
                minicode_launch::DEBUG_REFUSAL
            );
        }
    }
}
