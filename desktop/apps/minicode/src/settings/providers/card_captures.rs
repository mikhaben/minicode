use super::*;
use crate::settings::remaining::kit_captures::capture_window;
use crate::support::mock_fault::FaultControl;
use minicode_launch::Action;
use minicode_ui::locator::Find;
use serde_json::json;

struct Frame {
    page: Entity<ProvidersPage>,
    width: f32,
}

impl Render for Frame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .p_6()
            .child(div().w(px(self.width)).child(self.page.clone()))
    }
}

#[test]
#[ignore = "off-screen provider cards; set CLI_CARD_CAPTURE_OUT to a scratch directory"]
fn capture_provider_cli_card_states() {
    let out = std::path::PathBuf::from(std::env::var("CLI_CARD_CAPTURE_OUT").expect("output"));
    std::fs::create_dir_all(&out).expect("capture directory");
    let (mut capture, frame, _data, server, runtime) = capture_window(|machine, cx| Frame {
        page: cx.new(|cx| ProvidersPage::new(machine, HarnessId::new("antigravity"), cx)),
        width: 640.,
    });
    let page = frame.read_with(capture.app(), |frame, _| frame.page.clone());
    capture
        .until("installed CLI with an update", |cx| {
            page.read_with(cx, |page, cx| {
                page.loaded
                    && page.binary.is_some()
                    && !page.busy
                    && Updates::control(&page.updates, page.harness, cx).is_some()
            })
        })
        .expect("installed card");
    capture.save_png(&out.join("provider-installed.png"));

    let faults = FaultControl::open(runtime.handle(), &server);
    let paths = (0..24)
        .map(|index| format!("/synthetic/home/build-{index}/toolchain/bin"))
        .collect::<Vec<_>>()
        .join(", ");
    faults.send(json!({
        "action": "fail", "method": "providers.inspect", "match": {"provider": "antigravity"},
        "error": {"code": "unavailable", "reason": "harness_not_installed",
            "message": format!("agy is not installed on this machine or is missing from its PATH (searched {paths})"),
            "retryable": false, "uncertain": false},
    }));
    page.update(capture.app(), |page, cx| page.inspect(None, cx));
    capture
        .until("missing CLI", |cx| {
            page.read_with(cx, |page, _| {
                matches!(page.cli_issue, Some(CliInspectionIssue::Missing)) && page.error.is_none()
            })
        })
        .expect("the typed missing response is separate from actionable errors");
    capture.settle("missing CLI");
    capture.save_png(&out.join("provider-missing.png"));
    frame.update(capture.app(), |frame, cx| {
        frame.width = 330.;
        cx.notify();
    });
    capture.settle("narrow missing CLI");
    capture.save_png(&out.join("provider-missing-narrow.png"));
    capture
        .replay(
            "change the CLI path",
            vec![
                Action::Click(Find::Id("provider-path-actions-0".into())),
                Action::Click(Find::Label("Change path…".into())),
                Action::Wait(Find::Label("Save".into())),
            ],
        )
        .expect("the existing path action remains available");
    capture
        .replay(
            "cancel the path dialog",
            vec![Action::Click(Find::Id("cancel-provider-path".into()))],
        )
        .expect("cancel path edit");

    let message = "Choose an absolute executable path named for the harness";
    faults.send(json!({
        "action": "fail", "method": "providers.inspect", "match": {"provider": "antigravity"},
        "error": {"code": "bad_request", "reason": "harness_binary_invalid",
            "message": message, "retryable": false, "uncertain": false},
    }));
    page.update(capture.app(), |page, cx| {
        page.setting(
            SettingKey::ProvidersBinaryPaths,
            json!({"antigravity": "/synthetic/invalid/agy"}),
            cx,
        )
    });
    capture
        .until("path validation failure", |cx| {
            page.read_with(cx, |page, _| {
                matches!(&page.cli_issue, Some(CliInspectionIssue::InvalidBinary(error)) if error == message)
            })
        })
        .expect("unexpected failures retain their actionable reason");
    capture.settle("path validation failure");
    capture.save_png(&out.join("provider-path-error-narrow.png"));

    for (reason, code, message, name) in [
        (
            "permission_denied",
            "forbidden",
            "This machine denied permission to inspect the executable.",
            "provider-access-denied.png",
        ),
        (
            "probe_timed_out",
            "timeout",
            "The executable did not respond to the version check.",
            "provider-probe-failed.png",
        ),
    ] {
        faults.send(json!({
            "action": "fail", "method": "providers.inspect", "match": {"provider": "antigravity"},
            "error": {"code": code, "reason": reason, "message": message,
                "retryable": false, "uncertain": false},
        }));
        page.update(capture.app(), |page, cx| page.inspect(None, cx));
        capture
            .until(name, |cx| {
                page.read_with(cx, |page, _| match &page.cli_issue {
                    Some(CliInspectionIssue::Permission(error)) if code == "forbidden" => {
                        error == message
                    }
                    Some(CliInspectionIssue::Failed(error)) if code == "timeout" => {
                        error == message
                    }
                    _ => false,
                })
            })
            .expect("non-install failures keep their reason and do not become missing");
        capture.settle(name);
        capture.save_png(&out.join(name));
    }
}
