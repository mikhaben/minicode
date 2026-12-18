use super::*;
use minicode_protocol::accounts::{UsageFailure, UsageFailureReason, UsageReport};

impl AccountStore {
    pub(crate) async fn note_restriction(
        &self,
        record: &Record,
        restriction: super::super::provider_error::Restriction,
        retry_at: Option<i64>,
    ) -> Result<(), AccountsError> {
        let canonical = crate::usage::pool_key(record.provider, &record.id);
        let identity = record.identity_key.clone();
        let place = format!("place:{}:%", record.provider.as_str());
        let pool = format!("pool:{}:%", record.provider.as_str());
        let pi = if record.provider == Provider::Claude {
            "pi:anthropic"
        } else {
            "pi:openai-codex"
        };
        let now = self.env.clock.now_ms();
        self.store.write(move |tx| {
            let mut reports = {
                let mut statement = tx.prepare(
                    "SELECT source, result FROM account_usage WHERE source LIKE ?1 OR source LIKE ?2 OR source = ?3",
                )?;
                let rows = statement.query_map(params![place, pool, pi], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?;
                let mut reports = Vec::new();
                for row in rows {
                    let (key, text) = row?;
                    if let Some(report) = serde_json::from_str::<UsageReport>(&text).ok()
                        .filter(|report| report.identity_key.as_deref() == Some(identity.as_str()))
                    {
                        reports.push((key, report));
                    }
                }
                reports
            };
            if !reports.iter().any(|(key, _)| key == &canonical) {
                let report = reports.iter().map(|(_, report)| report)
                    .max_by_key(|report| report.fetched_at)
                    .cloned()
                    .unwrap_or_else(|| UsageReport {
                    windows: Vec::new(),
                    resets: Vec::new(),
                    failure: None,
                    fetched_at: None,
                    retry_at: None,
                    identity_key: Some(identity),
                });
                reports.push((canonical, report));
            }
            for (key, mut report) in reports {
                report.failure = Some(UsageFailure {
                    reason: UsageFailureReason::AccountRestricted,
                    message: restriction.message().to_owned(),
                });
                report.retry_at = report.retry_at.max(retry_at);
                let text = serde_json::to_string(&report).map_err(|_| StoreError::Decode { what: "account restriction".into() })?;
                tx.execute(
                    "INSERT INTO account_usage (source, result, fetched_at) VALUES (?1, ?2, ?3) ON CONFLICT (source) DO UPDATE SET result = excluded.result, fetched_at = excluded.fetched_at",
                    params![key, text, now],
                )?;
            }
            Ok(())
        }).await?;
        Ok(())
    }
}
