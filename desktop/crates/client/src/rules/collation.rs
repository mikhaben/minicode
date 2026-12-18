use std::cmp::Ordering;
use std::sync::OnceLock;

use icu_collator::{Collator, CollatorBorrowed, options::CollatorOptions};
use icu_locale_core::Locale;

static APP_COLLATOR: OnceLock<CollatorBorrowed<'static>> = OnceLock::new();

fn collator(locale: &str) -> Result<CollatorBorrowed<'static>, String> {
    let locale = match locale {
        "C" | "POSIX" => Locale::UNKNOWN,
        value => Locale::try_from_str(value).map_err(|error| {
            format!("Cannot parse collation locale {value:?}: {error}; choose a BCP 47 locale")
        })?,
    };
    Collator::try_new((&locale).into(), CollatorOptions::default())
        .map_err(|error| format!("Cannot load collation for {locale}: {error}"))
}

pub fn compare_in(locale: &str, a: &str, b: &str) -> Result<Ordering, String> {
    Ok(collator(locale)?.compare(a, b))
}

pub fn locale_compare(a: &str, b: &str) -> Ordering {
    APP_COLLATOR
        .get_or_init(|| {
            let locale = sys_locale::get_locale().unwrap_or_else(|| "und".to_owned());
            collator(&locale).unwrap_or_else(|error| panic!("{error}"))
        })
        .compare(a, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accented_names_follow_the_chosen_locales_tailoring_and_case_order() {
        assert_eq!(locale_compare("éclair", "zebra"), Ordering::Less);
        assert_eq!(compare_in("en", "éclair", "zebra"), Ok(Ordering::Less));
        assert_eq!(compare_in("en", "alpha", "Alpha"), Ok(Ordering::Less));
        assert_eq!(compare_in("en", "ä", "z"), Ok(Ordering::Less));
        assert_eq!(compare_in("sv", "ä", "z"), Ok(Ordering::Greater));
        assert_eq!(compare_in("en", "é", "e\u{301}"), Ok(Ordering::Equal));
    }
}
