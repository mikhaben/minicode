mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext, TestAppContext};
use minicode_connection::link::{
    CommandError, ConnectInfoSource, ConnectRefusal, InfoError, InfoFuture, MachineStatus,
    RefusalReason,
};
use minicode_connection::machines::{Bridge, MachineId, Machines};
use minicode_connection::minicode_protocol::sessions::{ProjectsList, ProjectsListParams};
use support::{options, serve};

const WAIT: Duration = Duration::from_secs(10);

struct Refusing;

impl ConnectInfoSource for Refusing {
    fn connect_info(&self) -> InfoFuture {
        Box::pin(async {
            Err(InfoError::Refused(ConnectRefusal {
                reason: RefusalReason::AppOutdated,
                message: "the local backend is newer".into(),
            }))
        })
    }
}

mod connection {
    mod machines {
        use super::super::*;

        #[gpui::test]
        async fn a_machines_status_and_its_unknown_peers_reach_the_ui(cx: &mut TestAppContext) {
            cx.executor().allow_parking();
            let runtime = minicode_connection::runtime().expect("the connection runtime");
            let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options()));
            machines.update(cx, |machines, cx| {
                machines.connect(MachineId::local(), Arc::new(Refusing), cx);
            });
            let started = Instant::now();
            let status = loop {
                cx.run_until_parked();
                let status = machines.read_with(cx, |machines, _| {
                    machines.status(&MachineId::local()).cloned()
                });
                if matches!(status, Some(MachineStatus::Failed { .. })) || started.elapsed() > WAIT
                {
                    break status;
                }
                std::thread::sleep(Duration::from_millis(10));
            };
            assert!(
                matches!(&status, Some(MachineStatus::Failed { reason, .. }) if reason == "app_outdated"),
                "{status:?}"
            );
            let unknown = MachineId("peer-gone".into());
            let answer = machines
                .read_with(cx, |machines, cx| {
                    machines.request::<ProjectsList>(&unknown, ProjectsListParams::default(), cx)
                })
                .await;
            assert_eq!(
                answer,
                Err(CommandError::UnknownMachine("peer-gone".into()))
            );
        }

        #[gpui::test]
        async fn a_bridged_machine_answers_through_its_bridge(cx: &mut TestAppContext) {
            cx.executor().allow_parking();
            let runtime = minicode_connection::runtime().expect("the connection runtime");
            let server = serve("demo");
            let remote = MachineId("gateway".into());
            let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options()));
            machines.update(cx, |machines, cx| {
                machines.connect_url(MachineId::local(), &server.url, &server.ticket, cx);
                machines
                    .bridge(
                        remote.clone(),
                        Bridge {
                            via: MachineId::local(),
                            env: "mock-remote".into(),
                        },
                        cx,
                    )
                    .expect("an SSH machine");
            });
            let projects = |id: MachineId, cx: &mut TestAppContext| {
                machines.read_with(cx, move |machines, cx| {
                    machines.request::<ProjectsList>(&id, ProjectsListParams::default(), cx)
                })
            };
            let local = projects(MachineId::local(), cx)
                .await
                .expect("local projects");
            let bridged = projects(remote.clone(), cx).await.expect("remote projects");
            assert!(!bridged.is_empty());
            assert!(
                bridged
                    .iter()
                    .all(|project| local.iter().all(|mine| mine.id != project.id)),
                "the bridged machine answered with this machine's projects"
            );
            machines.read_with(cx, |machines, _| {
                assert_eq!(
                    machines.status(&remote),
                    machines.status(&MachineId::local())
                );
            });
            machines.update(cx, |machines, cx| machines.disconnect(&remote, cx));
            let gone = projects(remote, cx).await;
            assert_eq!(gone, Err(CommandError::UnknownMachine("gateway".into())));
        }
    }
}
