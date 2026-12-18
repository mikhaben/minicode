use super::*;
use crate::project_picker::{PickerLook, PickerProject, ProjectPicker, ProjectPickerEvent};
use minicode_connection::leases::{Lease, Leases};
use minicode_connection::minicode_protocol::sessions::ProjectsTopic;

pub(super) struct EmptyProject {
    pub picker: Entity<ProjectPicker>,
    cwd: String,
    scope: crate::scope::Scope,
    _lease: Lease,
    _observer: Subscription,
    _events: Subscription,
}

impl EmptyProject {
    pub fn new(machine: &Machine, cx: &mut Context<SessionView>) -> Self {
        let picker = cx.new(|cx| {
            let mut picker = ProjectPicker::new(String::new(), cx);
            picker.set_look(PickerLook::Heading, false);
            picker.name_any_folder();
            picker.offer_new_project(true);
            picker
        });
        let leases = Leases::<ProjectsTopic>::shared(cx);
        let lease = leases.update(cx, |leases, cx| {
            leases.acquire(
                &machine.machines,
                &machine.id,
                String::new(),
                Default::default(),
                cx,
            )
        });
        let id = machine.id.clone();
        let scope = crate::scope::Scope {
            env: (machine.id != minicode_connection::machines::MachineId::local())
                .then(|| machine.id.0.clone()),
        };
        let choices_scope = scope.clone();
        let source = leases.clone();
        picker.update(cx, |picker, cx| {
            picker.projects_with(
                Rc::new(move |cx| {
                    source
                        .read(cx)
                        .state(&id, "")
                        .value()
                        .into_iter()
                        .flatten()
                        .map(|project| {
                            let mut choice = PickerProject::of_host(project);
                            choice.path = choices_scope.path(&project.cwd);
                            choice
                        })
                        .collect()
                }),
                cx,
            );
        });
        let observer = cx.observe(&leases, |view: &mut SessionView, _, cx| {
            view.empty_project.picker.update(cx, |_, cx| cx.notify());
        });
        let opening_machine = machine.id.clone();
        let events = cx.subscribe(
            &picker,
            move |_: &mut SessionView, _, event, cx| match event {
                ProjectPickerEvent::Selected(path) => {
                    cx.emit(SessionEvent::PickProject(path.clone()))
                }
                ProjectPickerEvent::OpenProject => {
                    cx.emit(SessionEvent::AddProject(opening_machine.clone()))
                }
                ProjectPickerEvent::All => {}
            },
        );
        Self {
            picker,
            cwd: String::new(),
            scope,
            _lease: lease,
            _observer: observer,
            _events: events,
        }
    }

    pub fn sync(&mut self, cwd: &str, cx: &mut Context<SessionView>) {
        if self.cwd != cwd {
            self.cwd = cwd.to_owned();
            self.picker.update(cx, |picker, cx| {
                picker.set_cwd(self.scope.path(cwd), None, cx)
            });
        }
    }
}
