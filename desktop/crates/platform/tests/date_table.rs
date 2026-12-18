const TABLE: &str = include_str!("../src/date/cldr-patterns.tsv");
const INTL: &str = include_str!("fixtures/intl-dates.tsv");
const WORKSPACE_LOCK: &str = include_str!("../../../Cargo.lock");
const GENERATOR_LOCK: &str = include_str!("../../../scripts/date-patterns/Cargo.lock");

fn after<'a>(text: &'a str, marker: &str) -> &'a str {
    let start = text
        .find(marker)
        .unwrap_or_else(|| panic!("no {marker:?} in {text:.120}"))
        + marker.len();
    text[start..]
        .split([' ', ';', ',', '\'', '"', '\n'])
        .next()
        .unwrap_or_default()
}

fn locked_version<'a>(lock: &'a str, package: &str) -> &'a str {
    after(lock, &format!("name = \"{package}\"\nversion = \""))
}

mod platform {
    mod date_table {
        use super::super::*;

        #[test]
        fn the_pattern_table_comes_from_the_cldr_of_the_intl_it_matches() {
            let table = after(TABLE, "# CLDR ");
            let intl = after(INTL, ", CLDR ");
            let major = |version: &str| version.split('.').next().unwrap_or_default().to_owned();
            assert_eq!(
                major(table),
                major(intl),
                "cldr-patterns.tsv is CLDR {table}, intl-dates.tsv is CLDR {intl}; regenerate both from one CLDR release"
            );
        }

        #[test]
        fn the_pattern_table_was_matched_by_the_icu4x_the_app_formats_with() {
            let table = after(TABLE, "icu_datetime ");
            assert_eq!(locked_version(WORKSPACE_LOCK, "icu_datetime"), table);
            assert_eq!(locked_version(GENERATOR_LOCK, "icu_datetime"), table);
        }
    }
}
