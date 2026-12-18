mod support;

use std::time::{Duration, Instant};

use gpui::{AppContext, TestAppContext};
use minicode_connection::leases::{Leases, ReadState};
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_protocol::agent::{AgentsActive, AgentsActiveParams};
use support::flow::{Sent, observed};
use support::{options, serve};

const WAIT: Duration = Duration::from_secs(10);

fn count(sent: &Sent, needle: &str) -> usize {
    sent.frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter(|frame| frame.contains(needle))
        .count()
}

mod connection {
    mod leases {
        use super::super::*;

        #[gpui::test]
        async fn two_holders_share_one_subscription_until_the_last_lets_go(
            cx: &mut TestAppContext,
        ) {
            cx.executor().allow_parking();
            let runtime = minicode_connection::runtime().expect("the connection runtime");
            let server = serve("demo");
            let (options, sent) = observed(options());
            let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options));
            machines.update(cx, |machines, cx| {
                machines.connect_url(MachineId::local(), &server.url, &server.ticket, cx);
            });
            let leases = cx.update(Leases::<AgentsActive>::shared);
            let local = MachineId::local();
            let acquire = |cx: &mut TestAppContext| {
                leases.update(cx, |leases, cx| {
                    leases.acquire(
                        &machines,
                        &local,
                        String::new(),
                        AgentsActiveParams::default(),
                        cx,
                    )
                })
            };
            let first = acquire(cx);
            let second = acquire(cx);
            let started = Instant::now();
            loop {
                cx.run_until_parked();
                let state = leases.read_with(cx, |leases, _| leases.state(&local, ""));
                if matches!(state, ReadState::Live(_)) {
                    break;
                }
                assert!(
                    started.elapsed() < WAIT,
                    "agents.active never went live: {state:?}"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(count(&sent, "\"agents.active\""), 1);
            assert_eq!(
                cx.update(Leases::<AgentsActive>::shared),
                leases,
                "every caller reaches the same store"
            );

            drop(first);
            cx.run_until_parked();
            assert!(matches!(
                leases.read_with(cx, |leases, _| leases.state(&local, "")),
                ReadState::Live(_)
            ));
            assert_eq!(count(&sent, "\"t\":\"unsub\""), 0);

            drop(second);
            cx.run_until_parked();
            assert_eq!(
                leases.read_with(cx, |leases, _| leases.state(&local, "")),
                ReadState::Loading
            );
            let started = Instant::now();
            while count(&sent, "\"t\":\"unsub\"") == 0 {
                assert!(
                    started.elapsed() < WAIT,
                    "the last release never unsubscribed"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        fn until_state(
            cx: &mut TestAppContext,
            leases: &gpui::Entity<Leases<AgentsActive>>,
            label: &str,
            done: impl Fn(
                &ReadState<
                    <AgentsActive as minicode_connection::minicode_protocol::Topic>::Snapshot,
                >,
            ) -> bool,
        ) {
            let started = Instant::now();
            loop {
                cx.run_until_parked();
                let state = leases.read_with(cx, |leases, _| leases.state(&MachineId::local(), ""));
                if done(&state) {
                    return;
                }
                assert!(started.elapsed() < WAIT, "{label}: {state:?}");
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        #[gpui::test]
        async fn a_removed_machine_forgets_its_feeds_and_an_old_lease_never_closes_the_new_one(
            cx: &mut TestAppContext,
        ) {
            cx.executor().allow_parking();
            let runtime = minicode_connection::runtime().expect("the connection runtime");
            let server = serve("demo");
            let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options()));
            let local = MachineId::local();
            let connect = |cx: &mut TestAppContext| {
                machines.update(cx, |machines, cx| {
                    machines.connect_url(MachineId::local(), &server.url, &server.ticket, cx);
                })
            };
            connect(cx);
            let leases = cx.update(Leases::<AgentsActive>::shared);
            let acquire = |cx: &mut TestAppContext| {
                leases.update(cx, |leases, cx| {
                    leases.acquire(
                        &machines,
                        &local,
                        String::new(),
                        AgentsActiveParams::default(),
                        cx,
                    )
                })
            };
            let old = acquire(cx);
            until_state(cx, &leases, "agents.active goes live", |state| {
                matches!(state, ReadState::Live(_))
            });
            machines.update(cx, |machines, cx| machines.disconnect(&local, cx));
            cx.run_until_parked();
            assert_eq!(
                leases.read_with(cx, |leases, _| leases.state(&local, "")),
                ReadState::Loading,
                "the removed machine's feed is forgotten, not kept stale"
            );
            connect(cx);
            let new = acquire(cx);
            until_state(cx, &leases, "the new lease goes live", |state| {
                matches!(state, ReadState::Live(_))
            });
            drop(old);
            cx.run_until_parked();
            assert!(
                matches!(
                    leases.read_with(cx, |leases, _| leases.state(&local, "")),
                    ReadState::Live(_)
                ),
                "releasing the forgotten lease leaves the new one open"
            );
            drop(new);
        }
    }
}
