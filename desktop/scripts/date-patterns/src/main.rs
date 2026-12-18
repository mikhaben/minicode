use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use icu_datetime::provider::fields::{self, Field, FieldSymbol};
use icu_datetime::provider::pattern::{PatternItem, reference, runtime};
use icu_datetime::provider::skeleton::find_best_skeleton;
use icu_datetime::provider::skeleton::reference::Skeleton;
use icu_locale_core::Locale;
use icu_locale_fallback::{LocaleFallbackConfig, LocaleFallbacker};
use icu_provider::DataLocale;
use serde_json::Value;
use writeable::Writeable;

const CLDR: &str = "48.2.0";
const ICU4X: &str = "2.4.0";
const CALENDARS: [&str; 3] = ["gregorian", "buddhist", "persian"];
const TABLE: &str = "../../crates/platform/src/date/cldr-patterns.tsv";
const COLUMNS: [&str; 8] = [
    "calendar",
    "locale",
    "date",
    "date_with_year",
    "clock_12",
    "clock_24",
    "date_time",
    "clock",
];

type Row = [String; 6];

struct Cldr {
    root: PathBuf,
    likely: BTreeMap<String, String>,
    hours: BTreeMap<String, char>,
}

fn read_json(path: &Path) -> Result<Value, String> {
    let text =
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))
}

fn package(root: &Path, name: &str) -> PathBuf {
    root.join(name).join("package")
}

fn calendar_package(calendar: &str) -> String {
    match calendar {
        "gregorian" => "cldr-dates-full".to_owned(),
        other => format!("cldr-cal-{other}-full"),
    }
}

impl Cldr {
    fn open(root: &Path) -> Result<Cldr, String> {
        let core = package(root, "cldr-core");
        let version = read_json(&core.join("package.json"))?["version"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_default();
        if version != CLDR {
            return Err(format!(
                "{} holds CLDR {version}, this generator pins {CLDR}",
                core.display()
            ));
        }
        let likely = read_json(&core.join("supplemental/likelySubtags.json"))?["supplemental"]["likelySubtags"]
            .as_object()
            .ok_or("likelySubtags.json has no likelySubtags")?
            .iter()
            .filter_map(|(from, to)| Some((from.clone(), to.as_str()?.to_owned())))
            .collect();
        let hours =
            read_json(&core.join("supplemental/timeData.json"))?["supplemental"]["timeData"]
                .as_object()
                .ok_or("timeData.json has no timeData")?
                .iter()
                .filter_map(|(region, data)| {
                    Some((region.clone(), data["_preferred"].as_str()?.chars().next()?))
                })
                .collect();
        Ok(Cldr {
            root: root.to_owned(),
            likely,
            hours,
        })
    }

    fn locales(&self, calendar: &str) -> Result<Vec<String>, String> {
        let main = package(&self.root, &calendar_package(calendar)).join("main");
        let mut locales: Vec<String> = std::fs::read_dir(&main)
            .map_err(|error| format!("{}: {error}", main.display()))?
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .collect();
        locales.sort();
        Ok(locales)
    }

    fn region(&self, locale: &Locale) -> Option<String> {
        if let Some(region) = locale.id.region {
            return Some(region.to_string());
        }
        let language = locale.id.language.to_string();
        let keys = match locale.id.script {
            Some(script) => vec![format!("{language}-{script}"), language],
            None => vec![language],
        };
        keys.iter()
            .find_map(|key| self.likely.get(key))
            .and_then(|likely| Locale::try_from_str(likely).ok()?.id.region)
            .map(|region| region.to_string())
    }

    fn preferred_hour(&self, locale: &Locale) -> Result<char, String> {
        self.region(locale)
            .and_then(|region| self.hours.get(&region))
            .or_else(|| self.hours.get("001"))
            .copied()
            .ok_or_else(|| format!("{locale}: timeData has neither its region nor 001"))
    }

    fn row(&self, calendar: &str, name: &str) -> Result<Row, String> {
        let file = package(&self.root, &calendar_package(calendar))
            .join("main")
            .join(name)
            .join(format!("ca-{calendar}.json"));
        let data = read_json(&file)?;
        let formats = &data["main"][name]["dates"]["calendars"][calendar];
        let available = skeletons(&formats["dateTimeFormats"]["availableFormats"])
            .map_err(|error| format!("{}: {error}", file.display()))?;
        let glue = formats["dateTimeFormats-atTime"]["standard"]["short"]
            .as_str()
            .or_else(|| formats["dateTimeFormats"]["short"].as_str())
            .ok_or_else(|| format!("{}: no short date-time glue", file.display()))?;
        let locale = Locale::try_from_str(name).map_err(|error| format!("{name}: {error}"))?;
        let preferred = self.preferred_hour(&locale)?;
        let (time, hour) = match preferred {
            'h' => ("hms", fields::Hour::H12),
            'K' => ("hms", fields::Hour::H11),
            'H' => ("Hms", fields::Hour::H23),
            other => {
                return Err(format!(
                    "{name}: timeData prefers hour {other:?}, which ICU4X cannot format"
                ));
            }
        };
        let best = |skeleton: &str, hour: Option<fields::Hour>| {
            best_pattern(&available, skeleton, hour)
                .map_err(|error| format!("{name} {calendar} {skeleton}: {error}"))
        };
        let date_time = glue
            .replace("{1}", &best("yMd", None)?)
            .replace("{0}", &best(time, Some(hour))?);
        Ok([
            best("MMMd", None)?,
            best("yMMMd", None)?,
            best("hmm", Some(fields::Hour::H12))?,
            best("HHmm", Some(fields::Hour::H23))?,
            date_time,
            if matches!(preferred, 'h' | 'K') {
                "12h"
            } else {
                "24h"
            }
            .to_owned(),
        ])
    }
}

fn skeletons(available: &Value) -> Result<BTreeMap<Skeleton, String>, String> {
    let entries = available.as_object().ok_or("no availableFormats")?;
    let mut skeletons = BTreeMap::new();
    for (key, pattern) in entries {
        if key.contains('-') {
            continue;
        }
        let (Ok(skeleton), Some(pattern)) = (Skeleton::try_from(key.as_str()), pattern.as_str())
        else {
            continue;
        };
        skeletons
            .entry(skeleton)
            .or_insert_with(|| pattern.to_owned());
    }
    Ok(skeletons)
}

fn kind(symbol: FieldSymbol) -> u8 {
    match symbol {
        FieldSymbol::Era => 0,
        FieldSymbol::Year(_) => 1,
        FieldSymbol::Month(_) => 2,
        FieldSymbol::Week(_) => 3,
        FieldSymbol::Day(_) => 4,
        FieldSymbol::Weekday(_) => 5,
        FieldSymbol::DayPeriod(_) => 6,
        FieldSymbol::Hour(_) => 7,
        FieldSymbol::Minute => 8,
        FieldSymbol::Second(_) | FieldSymbol::DecimalSecond(_) => 9,
        FieldSymbol::TimeZone(_) => 10,
    }
}

fn of_kind(fields: &[Field], symbol: FieldSymbol) -> Option<Field> {
    fields
        .iter()
        .copied()
        .find(|field| kind(field.symbol) == kind(symbol))
}

fn icu4c_adjusted_field(
    field: Field,
    requested: &[Field],
    matched: &[Field],
    hour: Option<fields::Hour>,
) -> Field {
    let mut field = field;
    match (field.symbol, hour) {
        (FieldSymbol::Hour(_), Some(hour)) => field.symbol = FieldSymbol::Hour(hour),
        (FieldSymbol::DayPeriod(_), Some(fields::Hour::H11 | fields::Hour::H12)) => {
            field.symbol = FieldSymbol::DayPeriod(fields::DayPeriod::AmPm)
        }
        _ => {}
    }
    if let (Some(wanted), Some(had)) = (
        of_kind(requested, field.symbol),
        of_kind(matched, field.symbol),
    ) && wanted.length != had.length
        && wanted.get_length_type() == had.get_length_type()
        && field.get_length_type() == wanted.get_length_type()
    {
        field.length = wanted.length;
    }
    field
}

fn best_pattern(
    available: &BTreeMap<Skeleton, String>,
    skeleton: &str,
    hour: Option<fields::Hour>,
) -> Result<String, String> {
    let requested = Skeleton::try_from(skeleton).map_err(|error| format!("{error:?}"))?;
    let found =
        find_best_skeleton(available, requested.as_slice()).ok_or("no availableFormats entry")?;
    if found.missing_fields > 0 {
        return Err(format!(
            "the best entry {:?} lacks {} requested fields",
            found.value, found.missing_fields
        ));
    }
    let pattern: reference::Pattern = found
        .value
        .parse()
        .map_err(|error| format!("{:?}: {error:?}", found.value))?;
    let items: Vec<PatternItem> = pattern
        .into_items()
        .into_iter()
        .map(|item| match item {
            PatternItem::Field(field) => PatternItem::Field(icu4c_adjusted_field(
                field,
                requested.as_slice(),
                found.skeleton.as_slice(),
                hour,
            )),
            literal => literal,
        })
        .collect();
    Ok(runtime::Pattern::from(&reference::Pattern::from(items))
        .write_to_string()
        .into_owned())
}

fn data_locale(name: &str) -> Result<DataLocale, String> {
    Locale::try_from_str(name)
        .map(|locale| DataLocale::from(&locale))
        .map_err(|error| format!("{name}: {error}"))
}

fn fallback_start(fallbacker: &LocaleFallbacker, locale: &DataLocale) -> String {
    fallbacker
        .for_config(LocaleFallbackConfig::default())
        .fallback_for(*locale)
        .get()
        .to_string()
}

fn inherited<'a>(
    fallbacker: &LocaleFallbacker,
    table: &'a BTreeMap<String, Row>,
    locale: &DataLocale,
    include_self: bool,
) -> Option<&'a Row> {
    let mut chain = fallbacker
        .for_config(LocaleFallbackConfig::default())
        .fallback_for(*locale);
    if !include_self {
        chain.step();
    }
    loop {
        if let Some(row) = table.get(&chain.get().to_string()) {
            return Some(row);
        }
        if chain.get().is_unknown() {
            return None;
        }
        chain.step();
    }
}

fn calendar_table(
    cldr: &Cldr,
    fallbacker: &LocaleFallbacker,
    calendar: &str,
) -> Result<BTreeMap<String, Row>, String> {
    let mut full = BTreeMap::new();
    for name in cldr.locales(calendar)? {
        let key = fallback_start(fallbacker, &data_locale(&name)?);
        let row = cldr.row(calendar, &name)?;
        if let Some(other) = full.insert(key.clone(), row.clone())
            && other != row
        {
            return Err(format!(
                "{calendar}: CLDR locales that ICU4X reads as {key} differ: {other:?} and {name} {row:?}"
            ));
        }
    }
    let mut table = full.clone();
    let mut specific_first: Vec<String> = full.keys().cloned().collect();
    specific_first.sort_by_key(|key| std::cmp::Reverse(key.matches('-').count()));
    for key in specific_first {
        let locale = data_locale(&key)?;
        if locale.is_unknown() {
            continue;
        }
        if inherited(fallbacker, &table, &locale, false) != table.get(&key) {
            continue;
        }
        let row = table.remove(&key).ok_or("a table key vanished")?;
        if unresolved(fallbacker, &table, &full)?.is_some() {
            table.insert(key, row);
        }
    }
    if let Some(key) = unresolved(fallbacker, &table, &full)? {
        return Err(format!(
            "{calendar}: {key} no longer resolves to its own patterns"
        ));
    }
    Ok(table)
}

fn unresolved(
    fallbacker: &LocaleFallbacker,
    table: &BTreeMap<String, Row>,
    full: &BTreeMap<String, Row>,
) -> Result<Option<String>, String> {
    for (key, row) in full {
        if inherited(fallbacker, table, &data_locale(key)?, true) != Some(row) {
            return Ok(Some(key.clone()));
        }
    }
    Ok(None)
}

fn generate(cldr: &Cldr) -> Result<String, String> {
    let fallbacker = LocaleFallbacker::new().static_to_owned();
    let mut text = format!(
        "# CLDR {CLDR} availableFormats, matched with icu_datetime {ICU4X}'s skeleton matcher and adjusted as ICU4C's DateTimePatternGenerator does for V8's Intl; regenerate with desktop/scripts/date-patterns/fetch-cldr.sh, then cargo run in desktop/scripts/date-patterns\n{}\n",
        COLUMNS.join("\t")
    );
    for calendar in CALENDARS {
        for (locale, row) in calendar_table(cldr, &fallbacker, calendar)? {
            if row.iter().any(|cell| cell.contains(['\t', '\n'])) {
                return Err(format!(
                    "{calendar} {locale}: a pattern holds a tab or newline"
                ));
            }
            text.push_str(&format!("{calendar}\t{locale}\t{}\n", row.join("\t")));
        }
    }
    Ok(text)
}

fn run() -> Result<(), String> {
    let mut arguments = std::env::args().skip(1);
    let root = arguments
        .next()
        .ok_or("usage: minicode-date-patterns <cldr folder from fetch-cldr.sh> [--check]")?;
    let check = arguments.next().as_deref() == Some("--check");
    let text = generate(&Cldr::open(Path::new(&root))?)?;
    let table = Path::new(env!("CARGO_MANIFEST_DIR")).join(TABLE);
    if check {
        let current = std::fs::read_to_string(&table)
            .map_err(|error| format!("{}: {error}", table.display()))?;
        if current != text {
            return Err(format!(
                "{} is not what CLDR {CLDR} generates; rerun without --check",
                table.display()
            ));
        }
        return Ok(());
    }
    std::fs::write(&table, text).map_err(|error| format!("{}: {error}", table.display()))
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("date-patterns: {error}");
            ExitCode::FAILURE
        }
    }
}
