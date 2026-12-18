use std::collections::HashMap;

use minicode_app_client::rules::account_store::{receive_sign_in, receive_usage};
use minicode_protocol::accounts::{
    AccountProvider, SignInProgress, UsageFetch, UsageReport, UsageResult,
};
use serde_json::{Value, json};

use super::super::typed;
use super::numeric_cases;

pub fn store(cases: &Value) -> Result<(), String> {
    numeric_cases(cases, |input| {
        let mut output = Vec::new();
        if input["kind"] == "usage" {
            let mut reports = HashMap::new();
            for incoming in input["reports"].as_array().ok_or("reports array")? {
                let report: Option<UsageReport> = typed(incoming, "usage report")?;
                receive_usage(
                    &mut reports,
                    "source".into(),
                    report.map(|usage| UsageResult::Fetch(UsageFetch { usage })),
                );
                output.push(json!(reports.get("source")));
            }
        } else {
            let mut progress = HashMap::new();
            for update in input["updates"].as_array().ok_or("updates array")? {
                let provider: AccountProvider = typed(&update["provider"], "provider")?;
                let next: Option<SignInProgress> = typed(&update["progress"], "sign in progress")?;
                receive_sign_in(&mut progress, provider, next);
                output.push(json!({ "claude": progress.get(&AccountProvider::Claude), "codex": progress.get(&AccountProvider::Codex) }));
            }
        }
        Ok(json!(output))
    })
}
