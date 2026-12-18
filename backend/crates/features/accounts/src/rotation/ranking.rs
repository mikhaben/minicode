use super::*;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Rank {
    pub(super) score: f64,
    pub(super) shortest_headroom: f64,
    pub(super) deadline: i64,
    pub(super) fetched_at: i64,
    pub(super) headroom: f64,
}

pub(super) fn rank(report: &UsageReport, identity: &str, now: i64) -> Option<Rank> {
    let fetched_at = report.fetched_at?;
    if report.failure.is_some()
        || report.identity_key.as_deref() != Some(identity)
        || fetched_at > now
        || now.saturating_sub(fetched_at) > FRESH_MS
    {
        return None;
    }
    let windows: Vec<_> = report
        .windows
        .iter()
        .filter(|window| {
            window.model.is_none()
                && matches!(
                    window.kind,
                    LimitWindowKind::Session | LimitWindowKind::Weekly | LimitWindowKind::Monthly
                )
        })
        .collect();
    if windows.is_empty()
        || windows.iter().any(|window| {
            !window.used_percent.is_finite()
                || !(0.0..=100.0).contains(&window.used_percent)
                || window.window_minutes == 0
                || window.resets_at.is_some_and(|at| at <= now)
        })
    {
        return None;
    }
    let longest = windows.iter().max_by_key(|window| window.window_minutes)?;
    let shortest = windows.iter().min_by_key(|window| window.window_minutes)?;
    let deadline = longest.resets_at.unwrap_or_else(|| {
        now.saturating_add(
            i64::try_from(longest.window_minutes)
                .unwrap_or(i64::MAX)
                .saturating_mul(60_000),
        )
    });
    let headroom = 100.0
        - windows
            .iter()
            .map(|window| window.used_percent)
            .fold(0.0, f64::max);
    let hours = (deadline.saturating_sub(now).max(60_000) as f64) / 3_600_000.0;
    Some(Rank {
        score: headroom / hours,
        shortest_headroom: 100.0 - shortest.used_percent,
        deadline,
        fetched_at,
        headroom,
    })
}

pub(crate) fn refused_by_account(report: &UsageReport, identity: &str) -> bool {
    report.identity_key.as_deref() == Some(identity)
        && report.failure.as_ref().is_some_and(|failure| {
            failure.reason == UsageFailureReason::UsageLimited
                || super::super::provider_error::blocks_account(failure.reason)
        })
}

fn valid_reading(report: &UsageReport, identity: &str, now: i64) -> bool {
    rank(report, identity, now).is_some()
}

pub(crate) fn current_reading(report: &UsageReport, identity: &str, now: i64) -> bool {
    valid_reading(report, identity, now) || refused_by_account(report, identity)
}

pub(crate) fn scoped(mut report: UsageReport, groups: Option<&[String]>) -> UsageReport {
    let Some(groups) = groups else {
        return report;
    };
    report.windows.retain(|window| {
        window
            .model
            .as_ref()
            .is_some_and(|model| groups.contains(model))
    });
    if groups.iter().any(|group| {
        !report
            .windows
            .iter()
            .any(|window| window.model.as_ref() == Some(group))
    }) || report.windows.iter().any(|window| {
        !matches!(
            window.kind,
            LimitWindowKind::Session | LimitWindowKind::Weekly | LimitWindowKind::Monthly
        ) || window.resets_at.is_none()
    }) {
        report.windows.clear();
    }
    for window in &mut report.windows {
        window.model = None;
    }
    report
}

pub(crate) fn model_groups(models: &[String], report: &UsageReport) -> Option<Vec<String>> {
    let mut known: Vec<&str> = report
        .windows
        .iter()
        .filter_map(|window| window.model.as_deref())
        .collect();
    known.sort_unstable();
    known.dedup();
    if models.is_empty() {
        return None;
    }
    let mut groups = models
        .iter()
        .map(|model| group_of(model, &known).map(str::to_owned))
        .collect::<Option<Vec<_>>>()?;
    groups.sort();
    groups.dedup();
    Some(groups)
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

fn group_of<'a>(model: &str, groups: &[&'a str]) -> Option<&'a str> {
    let native = model.rsplit_once(':').map_or(model, |(_, id)| id);
    let model_words = words(native);
    let mut best: Option<(usize, &'a str)> = None;
    let mut tied = false;
    for group in groups {
        let group_words = words(group);
        if group_words.is_empty() || !group_words.iter().all(|word| model_words.contains(word)) {
            continue;
        }
        match best {
            Some((length, _)) if length > group_words.len() => {}
            Some((length, _)) if length == group_words.len() => tied = true,
            _ => {
                best = Some((group_words.len(), group));
                tied = false;
            }
        }
    }
    if tied {
        None
    } else {
        best.map(|(_, group)| group)
    }
}

pub(crate) fn fresh(report: &UsageReport, identity: &str, now: i64) -> bool {
    rank(report, identity, now).is_some_and(|rank| rank.headroom > 0.0)
}

pub(super) fn eligible(account: &AccountView, excluded: &[String], now: i64) -> bool {
    ineligible(account, excluded, now).is_none()
}

pub(super) fn ineligible(account: &AccountView, excluded: &[String], now: i64) -> Option<Unfit> {
    if excluded.contains(&account.id) {
        return Some(Unfit::Excluded);
    }
    match account.status {
        AccountStatus::Ok => {}
        AccountStatus::Uncertain => return Some(Unfit::RefreshUncertain),
        AccountStatus::Reconnect | AccountStatus::Unknown => {
            return Some(Unfit::Reconnect);
        }
    }
    if !account.pooled {
        return Some(Unfit::NotPooled);
    }
    if account.expires_at.is_some_and(|expires| expires <= now) {
        return Some(Unfit::Expired);
    }
    if !matches!(
        account.kind,
        AccountKind::Oauth | AccountKind::Token | AccountKind::Key
    ) {
        return Some(Unfit::UnsupportedKind);
    }
    None
}

pub(super) fn not_a_target(
    account: &AccountView,
    report: Option<&UsageReport>,
    excluded: &[String],
    now: i64,
) -> Option<Unfit> {
    if excluded.contains(&account.id) {
        return Some(Unfit::Excluded);
    }
    if !account.place_ids.is_empty() {
        return Some(Unfit::ActiveElsewhere);
    }
    if let Some(reason) = ineligible(account, excluded, now) {
        return Some(reason);
    }
    let Some(report) = report else {
        return Some(Unfit::NoUsage);
    };
    if report.identity_key.as_deref() == Some(account.identity_key.as_str())
        && let Some(failure) = &report.failure
    {
        match failure.reason {
            UsageFailureReason::SubscriptionPaused => return Some(Unfit::SubscriptionPaused),
            UsageFailureReason::CreditsExhausted => return Some(Unfit::CreditsExhausted),
            UsageFailureReason::NoSubscription => return Some(Unfit::PlanExcluded),
            UsageFailureReason::AccountRestricted => return Some(Unfit::AccessDenied),
            UsageFailureReason::UsageLimited => return Some(Unfit::NoHeadroom),
            _ => {}
        }
    }
    match rank(report, &account.identity_key, now) {
        None => Some(Unfit::UsageNotFresh),
        Some(rank) if rank.headroom <= 0.0 => Some(Unfit::NoHeadroom),
        Some(_) => None,
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "each argument is an independent fact of one pure selection rule (D3-D5)"
)]
pub(super) fn choose<'a>(
    current: &AccountView,
    current_report: &UsageReport,
    refused: bool,
    candidates: impl Iterator<Item = (&'a AccountView, &'a UsageReport)>,
    excluded: &[String],
    now: i64,
    last_change: Option<i64>,
    realign: bool,
) -> Option<&'a AccountView> {
    let current_identity = current_report.identity_key.as_deref()?;
    let current_rank = rank(current_report, current_identity, now);
    if current_rank.is_none() && !(refused && refused_by_account(current_report, current_identity))
    {
        return None;
    }
    let mut ranked: Vec<_> = candidates
        .filter_map(|(account, report)| {
            if account.id == current.id
                || not_a_target(account, Some(report), excluded, now).is_some()
            {
                return None;
            }
            Some((account, rank(report, &account.identity_key, now)?))
        })
        .collect();
    ranked.sort_by(|(a, x), (b, y)| {
        y.score
            .total_cmp(&x.score)
            .then_with(|| y.shortest_headroom.total_cmp(&x.shortest_headroom))
            .then_with(|| y.fetched_at.cmp(&x.fetched_at))
            .then_with(|| a.id.cmp(&b.id))
    });
    let (target, target_rank) = ranked.into_iter().next()?;
    let Some(current_rank) = current_rank else {
        return Some(target);
    };
    let exhausted = refused || current_rank.headroom <= 0.0;
    if exhausted
        || (realign && (excluded.contains(&current.id) || target_rank.score > current_rank.score))
    {
        return Some(target);
    }
    if excluded.contains(&current.id) {
        return Some(target);
    }
    if last_change.is_some_and(|at| now.saturating_sub(at) < COOLDOWN_MS) {
        return None;
    }
    (target_rank.score > current_rank.score && target_rank.deadline < current_rank.deadline)
        .then_some(target)
}
