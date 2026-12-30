use super::*;

fn release_wake(lab: &Lab) {
    let release = lab.root().join("pause/pi.wake.release");
    std::fs::create_dir_all(release.parent().expect("pause folder")).expect("pause folder");
    std::fs::write(release, b"").expect("release the wake");
}

async fn open_held(lab: &Lab, scenario: &str) -> Run {
    let mut request = lab.request("turn", &scenario_path(scenario), config());
    request
        .env
        .0
        .insert("MINICODE_TEST_PAUSE".into(), "pi.wake".into());
    Run::open(harness().as_ref(), request).await
}

fn wakes(signals: &[HarnessSignal]) -> usize {
    signals
        .iter()
        .filter(|signal| matches!(signal, HarnessSignal::TurnStarted { .. }))
        .count()
}

#[tokio::test]
async fn a_run_pi_starts_itself_is_a_wake() {
    let lab = Lab::new();
    let mut run = open_held(&lab, "self-started").await;
    assert_eq!(run.submit(input("go", config())).await, Admission::Accepted);
    run.settled(1).await;
    release_wake(&lab);
    let signals = run.settled(2).await;
    assert_eq!(outcomes(&signals), [&completed(), &completed()]);
    let started = signals
        .iter()
        .position(|signal| {
            *signal
                == HarnessSignal::TurnStarted {
                    wake: Wake {
                        reason: WakeReason::Harness,
                        summary: None,
                    },
                }
        })
        .expect("a wake");
    assert!(text(&signals[started..]).contains("The background job finished."));
    run.close().await;
}

#[tokio::test]
async fn a_stop_aborts_the_runs_pi_starts_itself() {
    let lab = Lab::new();
    let mut run = open_held(&lab, "self-started-after-stop").await;
    assert_eq!(run.submit(input("go", config())).await, Admission::Accepted);
    run.until("the turn streams", |signals| text(signals) == "Counting")
        .await;
    run.session.interrupt().await.expect("interrupted");
    run.settled(1).await;
    release_wake(&lab);
    let signals = run
        .until("Pi exits", |signals| {
            signals
                .iter()
                .any(|signal| matches!(signal, HarnessSignal::Exited { .. }))
        })
        .await;
    assert_eq!(outcomes(&signals), [&TurnOutcome::Cancelled]);
    assert_eq!(wakes(&signals), 0);
    assert!(!text(&signals).contains("Woke up anyway"));
    let aborts = lab
        .stdin("turn")
        .into_iter()
        .filter(|line| line["type"] == "abort")
        .count();
    assert_eq!(aborts, 1);
}
