use gpui::{
    AnyElement, Context, EventEmitter, Focusable, FontWeight, Hsla, IntoElement, PathBuilder,
    Render, SharedString, Window, canvas, div, linear_color_stop, linear_gradient, point,
    prelude::*, px,
};
use minicode_connection::link::MachineStatus;
use minicode_connection::minicode_protocol::remote::MachineConnection;
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::focus::TracksButton;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::popover::AnchorSlot;
use minicode_ui::theme;

use super::MachinesPage;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_11_5, PX_12, PX_13, PX_15, PX_20, TypeScaled};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum Selected {
    #[default]
    Hub,
    Device(String),
    Ssh(String),
    Peer(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum AddStep {
    Ssh,
    AllowAgents { machine_id: String },
}

pub struct PairRequested;
impl EventEmitter<PairRequested> for MachinesPage {}

struct Node {
    key: String,
    name: String,
    label: String,
    icon: HugeIcon,
    tone: Hsla,
    selected: Selected,
    incoming: bool,
    flow: Flow,
}

#[derive(Clone, Copy)]
enum Flow {
    Live,
    Wait,
    Idle,
    Muted,
    Bad,
}

impl Flow {
    fn seconds(self) -> Option<f32> {
        match self {
            Self::Live => Some(1.1),
            Self::Wait => Some(2.4),
            _ => None,
        }
    }
    fn stroke(self, look: &minicode_theme::Theme) -> Hsla {
        match self {
            Self::Live => look.done.opacity(0.55),
            Self::Wait => look.needs.opacity(0.5),
            Self::Bad => look.failed.opacity(0.55),
            Self::Idle => look.stroke_strong,
            Self::Muted => look.stroke_control,
        }
    }
    fn dash(self) -> [gpui::Pixels; 2] {
        match self {
            Self::Live | Self::Wait => [px(4.), px(6.)],
            Self::Bad => [px(1.), px(5.)],
            Self::Idle => [px(2.), px(5.)],
            Self::Muted => [px(2.), px(6.)],
        }
    }
}

#[derive(Clone)]
struct Wire {
    slot: AnchorSlot,
    tone: Hsla,
    incoming: bool,
    flow: Flow,
}

impl MachinesPage {
    fn add_node(&self, pair: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let look = *theme(cx);
        let id = if pair {
            "topology-pair-device"
        } else {
            "topology-add-machine"
        };
        let label = if pair {
            "Pair a device"
        } else {
            "Add a machine"
        };
        let focus = minicode_ui::focus::tab_stop(SharedString::from(id), window, cx);
        let target = minicode_ui::locator::locator(
            cx,
            minicode_ui::locator::Target::Press,
            Some(id.into()),
            label.into(),
        );
        div()
            .id(id)
            .debug_selector(move || id.into())
            .named(gpui::Role::Button, label)
            .track_button(&focus)
            .relative()
            .flex()
            .items_center()
            .gap(px(10.))
            .w_full()
            .min_h(px(52.))
            .pl(px(10.))
            .pr(px(12.))
            .py(px(9.))
            .rounded(RADIUS_DESKTOP.md)
            .border_1()
            .border_dashed()
            .border_color(look.stroke_control)
            .text_color(look.text_tertiary)
            .text_step(PX_13)
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .hover(move |style| style.text_color(look.text))
            .child(
                div()
                    .size(px(30.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::new(
                        if pair {
                            HugeIcon::QrCode
                        } else {
                            HugeIcon::Plus
                        },
                        px(16.),
                        look.text_tertiary,
                    )),
            )
            .child(label)
            .children(target)
            .children(
                focus
                    .is_focus_visible(window)
                    .then(|| minicode_ui::focus::ring(RADIUS_DESKTOP.md, px(0.), look.accent)),
            )
            .on_click(cx.listener(move |page, _, window, cx| page.open_add_node(pair, window, cx)))
            .on_key_down(
                cx.listener(move |page, event: &gpui::KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        cx.stop_propagation();
                        page.open_add_node(pair, window, cx);
                    }
                }),
            )
            .into_any_element()
    }

    fn open_add_node(&mut self, pair: bool, window: &mut Window, cx: &mut Context<Self>) {
        if pair {
            cx.emit(PairRequested);
        } else {
            self.adding = Some(AddStep::Ssh);
            self.setup_state = None;
            self.error = None;
            window.focus(&self.target.focus_handle(cx), cx);
            cx.notify();
        }
    }
    pub(crate) fn hub_name(&self) -> String {
        self.hub_description
            .as_ref()
            .map(|description| {
                description
                    .name
                    .as_ref()
                    .unwrap_or(&description.host_name)
                    .clone()
            })
            .unwrap_or_else(|| "This Mac".into())
    }

    fn node(
        &mut self,
        node: Node,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Wire) {
        let look = *theme(cx);
        let slot = self
            .node_anchors
            .entry(node.key.clone())
            .or_default()
            .clone();
        let wire = Wire {
            slot: slot.clone(),
            tone: node.flow.stroke(&look),
            incoming: node.incoming,
            flow: node.flow,
        };
        let selected = self.selected == node.selected;
        let id = SharedString::from(node.key.clone());
        let focus = minicode_ui::focus::tab_stop(id.clone(), window, cx);
        let keyboard_choice = node.selected.clone();
        let element = div()
            .id(id.clone())
            .debug_selector(move || id.to_string())
            .named(
                gpui::Role::Button,
                format!("{} {}", node.name, node.label.replace(" · ", " ")),
            )
            .aria_selected(selected)
            .track_button(&focus)
            .relative()
            .w_full()
            .flex()
            .items_center()
            .gap(px(10.))
            .pl(px(10.))
            .pr(px(12.))
            .py(px(9.))
            .rounded(RADIUS_DESKTOP.md)
            .border_1()
            .border_color(if selected {
                look.accent.opacity(0.6)
            } else {
                look.stroke_control
            })
            .bg(look.bg)
            .cursor_pointer()
            .hover(move |style| style.border_color(look.stroke_strong))
            .child(slot.probe())
            .children(
                focus
                    .is_focus_visible(window)
                    .then(|| minicode_ui::focus::ring(RADIUS_DESKTOP.md, px(0.), look.accent)),
            )
            .child(
                div()
                    .size(px(30.))
                    .rounded(RADIUS_DESKTOP.md)
                    .bg(look.fill_hover)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::new(node.icon, px(16.), look.text_tertiary)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .flex_1()
                    .gap(px(3.))
                    .child(
                        div()
                            .truncate()
                            .text_step(PX_13)
                            .font_weight(FontWeight::MEDIUM)
                            .child(node.name),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(5.))
                            .text_step(PX_11_5)
                            .children(node.label.split(" · ").enumerate().map(|(index, label)| {
                                let status = matches!(
                                    label,
                                    "Connected"
                                        | "Reconnecting"
                                        | "Needs sign-in"
                                        | "Update required"
                                        | "Unavailable"
                                        | "Disconnected"
                                );
                                let pill = status || index < 2 && !label.contains(',');
                                let ink = if label == "Needs sign-in"
                                    || label == "Update required"
                                    || label == "Reconnecting"
                                {
                                    look.needs
                                } else if status {
                                    node.tone
                                } else {
                                    look.text_secondary
                                };
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .when(pill, |view| {
                                        view.rounded(RADIUS_DESKTOP.xs)
                                            .px(px(6.))
                                            .h(px(18.))
                                            .text_step(minicode_ui::type_scale::PX_10_5)
                                            .bg(if status {
                                                ink.opacity(0.12)
                                            } else {
                                                look.fill_control
                                            })
                                            .font_weight(FontWeight::MEDIUM)
                                    })
                                    .text_color(if pill { ink } else { look.text_tertiary })
                                    .children(
                                        status.then(|| div().size(px(6.)).rounded_full().bg(ink)),
                                    )
                                    .children(match label {
                                        "SSH" => Some(Icon::new(HugeIcon::Terminal, px(11.), ink)),
                                        "Paired" => Some(Icon::new(HugeIcon::Link, px(11.), ink)),
                                        _ => None,
                                    })
                                    .child(label.to_owned())
                            })),
                    ),
            )
            .on_click(
                cx.listener(move |page, _, _, cx| page.select_node(node.selected.clone(), cx)),
            )
            .on_key_down(cx.listener(move |page, event: &gpui::KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    page.select_node(keyboard_choice.clone(), cx);
                }
            }))
            .into_any_element();
        (element, wire)
    }

    fn graph(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let look = *theme(cx);
        let width = f32::from(window.viewport_size().width) - 264.;
        let wide = width >= 820.;
        let hub_up = self.captured.as_ref().map_or_else(
            || matches!(self.local.status(cx), Some(MachineStatus::Open { .. })),
            |captured| {
                captured.service.state
                    == minicode_connection::minicode_desktop_service::State::Running
            },
        );
        let mut wires = Vec::new();
        let mut incoming = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .min_w_0()
            .flex_1()
            .child(
                div()
                    .text_step(PX_11_5)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(look.text_faint)
                    .child(format!("Can reach {}", self.hub_name()).to_uppercase()),
            );
        if !hub_up {
            incoming = incoming.child(
                div()
                    .id("devices-unavailable")
                    .debug_selector(|| "devices-unavailable".into())
                    .rounded(RADIUS_DESKTOP.md)
                    .border_1()
                    .border_color(look.stroke_control)
                    .p_3()
                    .text_color(look.text_tertiary)
                    .child("Devices unavailable")
                    .child(
                        div()
                            .mt_1()
                            .text_step(PX_11_5)
                            .child("Start the backend to see them"),
                    ),
            );
        }
        for device in self.devices.clone().into_iter().filter(|_| hub_up) {
            let state = if device.online {
                "Connected".to_owned()
            } else {
                self.date(device.last_seen_at, cx)
            };
            let node = Node {
                key: format!("connection-device-{}", device.device_id),
                name: device.name,
                label: format!(
                    "{} · {} · {}",
                    minicode_app_client::rules::backend_labels::device_kind_label(device.kind),
                    minicode_app_client::rules::labels::app_label(device.app.as_str()),
                    state,
                ),
                icon: super::icons::device_glyph(device.kind, device.icon.as_deref()),
                tone: if device.online {
                    look.done
                } else {
                    look.text_tertiary
                },
                selected: Selected::Device(device.device_id),
                incoming: true,
                flow: if device.online {
                    Flow::Live
                } else {
                    Flow::Idle
                },
            };
            let (node, wire) = self.node(node, window, cx);
            incoming = incoming.child(node);
            wires.push(wire);
        }
        incoming = incoming.children(hub_up.then(|| self.add_node(true, window, cx)));
        let mut outgoing = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .min_w_0()
            .flex_1()
            .child(
                div()
                    .text_step(PX_11_5)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(look.text_faint)
                    .child(format!("{} reaches", self.hub_name()).to_uppercase()),
            );
        let mut outgoing_nodes = Vec::new();
        for machine in self.machines.clone() {
            let problem = machine.problem.as_ref().map(|problem| problem.kind);
            let word = if !hub_up && machine.connection != MachineConnection::Disconnected {
                "Unavailable"
            } else {
                match problem {
                Some(minicode_connection::minicode_protocol::remote::MachineProblemKind::AuthRefused) => "Needs sign-in",
                Some(minicode_connection::minicode_protocol::remote::MachineProblemKind::HostKeyRefused) => "Needs sign-in",
                Some(minicode_connection::minicode_protocol::remote::MachineProblemKind::ProtocolMismatch) => "Update required",
                Some(_) => "Unavailable",
                None => match machine.connection {
                MachineConnection::Connected => "Connected",
                MachineConnection::Offline => "Reconnecting",
                MachineConnection::Disconnected => "Disconnected",
                MachineConnection::Unknown => "Unavailable",
                },
            }
            };
            let flow = if !hub_up {
                Flow::Muted
            } else if problem
                == Some(
                    minicode_connection::minicode_protocol::remote::MachineProblemKind::AuthRefused,
                )
            {
                Flow::Bad
            } else if problem.is_some() || machine.connection == MachineConnection::Offline {
                Flow::Wait
            } else if machine.connection == MachineConnection::Connected {
                Flow::Live
            } else {
                Flow::Muted
            };
            let tone = if matches!(flow, Flow::Bad) {
                look.failed
            } else if machine.problem.is_some() {
                look.needs
            } else if machine.connection == MachineConnection::Connected {
                look.done
            } else {
                look.text_tertiary
            };
            let node = Node {
                key: format!("connection-ssh-{}", machine.id),
                name: self
                    .descriptions
                    .get(&minicode_connection::machines::MachineId(format!(
                        "settings-ssh:{}",
                        machine.id
                    )))
                    .and_then(|description| description.name.clone())
                    .unwrap_or(machine.name),
                label: format!("SSH · {word}"),
                icon: super::icons::glyph(
                    self.descriptions
                        .get(&minicode_connection::machines::MachineId(format!(
                            "settings-ssh:{}",
                            machine.id
                        )))
                        .and_then(|description| description.icon.as_deref())
                        .unwrap_or("server"),
                ),
                tone,
                selected: Selected::Ssh(machine.id),
                incoming: false,
                flow,
            };
            outgoing_nodes.push(node);
        }
        let peers = self
            .captured
            .as_ref()
            .map(|captured| captured.peers.clone())
            .or_else(|| {
                self.services
                    .as_ref()
                    .map(|services| services.peers.read(cx).rows.clone())
            })
            .unwrap_or_default();
        for peer in peers {
            let status = self
                .services
                .as_ref()
                .and_then(|services| services.machines.read(cx).status(&peer.machine()));
            let open = matches!(&status, Some(MachineStatus::Open { .. }));
            let paired = peer.paired();
            let failed = matches!(&status, Some(MachineStatus::Failed { .. }));
            let word = if !peer.paired() {
                "Disconnected"
            } else if open {
                "Connected"
            } else if failed {
                "Unavailable"
            } else {
                "Reconnecting"
            };
            let node = Node {
                key: format!("connection-peer-{}", peer.environment_id),
                name: peer.name,
                label: format!("Paired · {word}"),
                icon: super::icons::glyph("computer"),
                tone: if !paired {
                    look.text_tertiary
                } else if open {
                    look.done
                } else if failed {
                    look.failed
                } else {
                    look.needs
                },
                selected: Selected::Peer(peer.environment_id),
                incoming: false,
                flow: if !paired {
                    Flow::Muted
                } else if open {
                    Flow::Live
                } else if failed {
                    Flow::Bad
                } else {
                    Flow::Wait
                },
            };
            outgoing_nodes.push(node);
        }
        if let Some(captured) = &self.captured {
            outgoing_nodes.sort_by_key(|node| {
                captured
                    .order
                    .iter()
                    .position(|selected| selected == &node.selected)
                    .expect("captured machine order")
            });
        }
        for node in outgoing_nodes {
            let (node, wire) = self.node(node, window, cx);
            outgoing = outgoing.child(node);
            wires.push(wire);
        }
        outgoing = outgoing.child(self.add_node(false, window, cx));
        let hub_state = self.service_word(cx);
        let mut hub_label = self.hub_name();
        if let Some(description) = &self.hub_description {
            hub_label.push(' ');
            hub_label.push_str(&minicode_app_client::rules::backend_labels::system_label(
                description,
            ));
        }
        hub_label.push(' ');
        hub_label.push_str(&hub_state);
        let hub_focus =
            minicode_ui::focus::tab_stop(SharedString::from("connection-hub"), window, cx);
        let hub = div()
            .id("connection-hub")
            .debug_selector(|| "connection-hub".into())
            .named(gpui::Role::Button, hub_label)
            .track_button(&hub_focus)
            .relative()
            .children(
                hub_focus
                    .is_focus_visible(window)
                    .then(|| minicode_ui::focus::ring(RADIUS_DESKTOP.xl, px(0.), look.accent)),
            )
            .when(wide, |view| view.w(px(290.)).flex_none())
            .when(!wide, |view| view.w_full())
            .flex()
            .flex_col()
            .items_center()
            .p(px(18.))
            .rounded(RADIUS_DESKTOP.xl)
            .border_1()
            .border_color(if self.selected == Selected::Hub {
                look.accent.opacity(0.6)
            } else {
                look.stroke_control
            })
            .bg(linear_gradient(
                180.,
                linear_color_stop(look.bg.blend(look.fill_subtle), 0.),
                linear_color_stop(look.bg.blend(look.fill_subtle.opacity(0.4)), 1.),
            ))
            .when(self.selected == Selected::Hub, |hub| {
                hub.outline(px(3.), px(0.), look.accent.opacity(0.12))
            })
            .cursor_pointer()
            .child(self.hub_anchor.probe())
            .child(
                div()
                    .size(px(56.))
                    .mb(px(10.))
                    .rounded(RADIUS_DESKTOP.lg)
                    .bg(look.fill_hover)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::new(
                        super::icons::glyph(
                            self.hub_description
                                .as_ref()
                                .and_then(|description| description.icon.as_deref())
                                .unwrap_or("laptop"),
                        ),
                        px(28.),
                        look.text_tertiary,
                    )),
            )
            .child(
                div()
                    .text_step(PX_15)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.hub_name()),
            )
            .children(self.hub_description.as_ref().map(|description| {
                div()
                    .mt(px(2.))
                    .text_step(PX_12)
                    .text_color(look.text_tertiary)
                    .child(minicode_app_client::rules::backend_labels::system_label(
                        description,
                    ))
            }))
            .child(div().mt(px(12.)).child(self.service_badge(cx)))
            .on_click(cx.listener(|page, _, _, cx| page.select_node(Selected::Hub, cx)));
        let hub_slot = self.hub_anchor.clone();
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(self.wire_since)
            .as_secs_f32();
        let animate = !cx.reduce_motion() && !minicode_ui::screenshot::capturing(cx);
        let dot = look.text_faint;
        let graph = div()
            .relative()
            .w_full()
            .flex()
            .items_center()
            .mt(px(42.))
            .when(wide, |view| view.gap(px((width * 0.07).clamp(40., 84.))))
            .when(!wide, |view| view.flex_col().gap(px(22.)));
        let graph = if wide {
            graph
                .child(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            paint_wires(&hub_slot, &wires, elapsed, animate, dot, window)
                        },
                    )
                    .absolute()
                    .size_full(),
                )
                .child(incoming)
                .child(hub)
                .child(outgoing)
        } else {
            graph
                .child(hub)
                .child(incoming.w_full())
                .child(outgoing.w_full())
        };
        graph.into_any_element()
    }

    pub(super) fn render_topology(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = *theme(cx);
        let graph = self.graph(window, cx);
        let graph = self.reveal.control("remote-machines", graph, cx);
        let detail = self.render_selected(window, cx);
        let dialogs = self.render_dialogs(cx);
        let peer_errors: Vec<String> = self.services.as_ref().map_or_else(Vec::new, |services| {
            let peers = services.peers.read(cx);
            peers.error.iter().chain(&peers.problems).cloned().collect()
        });
        div()
            .relative()
            .children(minicode_ui::locator::surface(
                cx,
                "connection-topology",
                "Connections",
            ))
            .text_color(look.text)
            .text_step(PX_13)
            .child(
                div()
                    .text_step(PX_20)
                    .line_height(PX_20.em(1.25).px())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Connections"),
            )
            .child(div().mt(px(6.)).text_step(PX_13.with_leading(minicode_ui::type_scale::LEADING_RELAXED)).text_color(look.text_tertiary)
                .child(format!("{}’s backend, the machines it runs agents on, and the devices paired with it.", self.hub_name())))
            .child(graph)
            .child(
                div()
                    .mt(px(30.))
                    .rounded(RADIUS_DESKTOP.xl)
                    .border_1()
                    .border_color(look.stroke_control)
                    .bg(look.fill_subtle)
                    .px(px(22.))
                    .py(px(20.))
                    .child(detail),
            )
            .children(
                self.error
                    .clone()
                    .map(|error| div().mt_3().text_color(look.failed).child(error)),
            )
            .children(peer_errors.into_iter().map(|error| {
                div()
                    .debug_selector(|| "paired-machines-problem".into())
                    .mt_3()
                    .text_step(PX_12)
                    .text_color(look.failed)
                    .child(format!("Paired machines: {error}"))
            }))
            .children(
                self.stream_errors
                    .iter()
                    .filter(|(source, _)| **source != "Monitor")
                    .map(|(source, error)| {
                        div()
                            .mt_2()
                            .text_step(PX_12)
                            .text_color(look.failed)
                            .child(format!("{source}: {error}"))
                    }),
            )
            .children(dialogs)
            .into_any_element()
    }
}

fn paint_wires(
    hub: &AnchorSlot,
    wires: &[Wire],
    elapsed: f32,
    animate: bool,
    dot: Hsla,
    window: &mut Window,
) {
    let Some(hub) = hub.bounds() else {
        return;
    };
    for wire in wires {
        let Some(node) = wire.slot.bounds() else {
            continue;
        };
        let (from, to) = if wire.incoming {
            (
                point(node.right(), node.center().y),
                point(hub.left(), hub.center().y),
            )
        } else {
            (
                point(hub.right(), hub.center().y),
                point(node.left(), node.center().y),
            )
        };
        let dx = (to.x - from.x) * 0.5;
        let control_a = point(from.x + dx, from.y);
        let control_b = point(to.x - dx, to.y);
        let phase = if animate {
            dash_phase(wire.flow.seconds(), elapsed, wire.incoming)
        } else {
            0.
        };
        let mut path = PathBuilder::stroke(px(1.5)).dash_array(&wire.flow.dash());
        path.move_to(point(from.x - px(phase), from.y));
        path.line_to(from);
        path.cubic_bezier_to(to, control_a, control_b);
        if let Ok(path) = path.build() {
            window.paint_path(path, wire.tone);
        }
        let at = if wire.incoming { to } else { from };
        window.paint_quad(
            gpui::fill(
                gpui::Bounds::new(at - point(px(2.5), px(2.5)), gpui::size(px(5.), px(5.))),
                dot,
            )
            .corner_radii(px(2.5)),
        );
    }
    if animate && wires.iter().any(|wire| wire.flow.seconds().is_some()) {
        minicode_ui::redraw::repaint_next_frame(window);
    }
}

fn dash_phase(seconds: Option<f32>, elapsed: f32, incoming: bool) -> f32 {
    let Some(seconds) = seconds else {
        return 0.;
    };
    let phase = (elapsed * 20. / seconds).rem_euclid(10.);
    if incoming {
        (10. - phase).rem_euclid(10.)
    } else {
        phase
    }
}

impl Render for MachinesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_topology(window, cx)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext, Modifiers, TestAppContext, px, size};
    use minicode_connection::fake_service::FakeService;
    use minicode_connection::machines::{MachineId, Machines};
    use minicode_connection::minicode_peer_store::{DeviceKey, MemorySecrets, PeerStore};
    use minicode_connection::peers::{PeerIdentity, PeerPorts};
    use serde_json::json;

    use super::{MachinesPage, Selected};
    use crate::machine::Machine;

    #[test]
    fn wire_flow_wraps_and_reverses_for_outgoing_connections() {
        assert_eq!(super::dash_phase(None, 1., true), 0.);
        assert!(super::dash_phase(Some(1.1), 1.1, false).abs() < 0.001);
        assert!((super::dash_phase(Some(1.1), 0.1375, false) - 2.5).abs() < 0.001);
        assert!((super::dash_phase(Some(1.1), 0.1375, true) - 7.5).abs() < 0.001);
    }

    #[gpui::test]
    fn topology_selection_keeps_service_actions_on_the_hub_and_ssh_on_its_machine(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let root = tempfile::tempdir().expect("isolated topology");
        let runtime = minicode_connection::runtime().expect("connection runtime");
        let fake = FakeService::default();
        let local = minicode_connection::local::LocalHost::new(
            fake.ports(root.path(), true, false),
            minicode_connection::local::LocalPolicy::InstallOnConnect,
            runtime.handle().clone(),
        );
        let peers = PeerPorts {
            store: PeerStore::new(
                root.path().join("peers.json"),
                Box::new(MemorySecrets::default()),
            ),
            key: DeviceKey::new(root.path().join("key")),
            app: "minicode",
        };
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        cx.update(|cx| {
            cx.set_reduce_motion(true);
            crate::settings::appearance::Preferences::default().apply(cx);
            crate::machine_services::start(
                &machines,
                local,
                peers,
                PeerIdentity {
                    name: "Synthetic app".into(),
                    icon: None,
                    updated_at: 0,
                },
                runtime.handle().clone(),
                cx,
            );
        });
        let server = crate::support::serve("demo");
        let source = std::sync::Arc::new(minicode_connection::link::ConnectInfo {
            url: server.url.clone(),
            ticket: server.ticket.clone(),
        });
        cx.update(|cx| {
            Machine::local(machines.clone(), source, cx);
        });
        crate::settings::flow_tests::until(cx, "topology hub opens", |cx| {
            matches!(
                machines.read(cx).status(&MachineId::local()),
                Some(minicode_connection::link::MachineStatus::Open { .. })
            )
        });
        let on = machines.clone();
        let (page, cx) = cx.add_window_view(|_, cx| {
            let mut page = MachinesPage::new(Machine { machines: on, id: MachineId::local() }, cx);
            page.devices_feed = None;
            page.feed = None;
            page.devices = serde_json::from_value(json!([{ "deviceId": "phone", "name": "Synthetic phone", "kind": "mobile", "app": "minicode", "createdAt": 0, "lastSeenAt": 0 }])).expect("synthetic phone");
            page.machines = serde_json::from_value(json!([{ "id": "ssh-1", "name": "Synthetic SSH", "ssh": { "target": "synthetic@invalid" }, "environmentId": "remote-env", "target": "linux-x64", "createdAt": 0, "connection": "connected" }])).expect("synthetic SSH machine");
            page
        });
        cx.simulate_resize(size(px(1400.), px(1200.)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("backend-controls").is_some());
        let hub = cx.debug_bounds("connection-hub").expect("hub");
        let phone = cx.debug_bounds("connection-device-phone").expect("phone");
        let remote = cx
            .debug_bounds("connection-ssh-ssh-1")
            .expect("SSH machine");
        assert!(phone.right() < hub.left() && hub.right() < remote.left());
        cx.simulate_click(phone.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            page.read_with(cx, |page, _| page.selected.clone()),
            Selected::Device("phone".into())
        );
        assert!(cx.debug_bounds("backend-controls").is_none());
        cx.simulate_click(remote.center(), Modifiers::none());
        cx.run_until_parked();
        let target = page.read_with(cx, |page, _| page.detail.id.clone());
        assert_ne!(target, MachineId::local());
        assert_eq!(
            machines.read_with(cx, |machines, _| machines
                .bridged(&target)
                .expect("SSH bridge")
                .env
                .clone()),
            "remote-env"
        );
        assert!(cx.debug_bounds("backend-controls").is_none());
        let add = cx
            .debug_bounds("topology-add-machine")
            .expect("add a machine row");
        cx.simulate_click(add.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            page.read_with(cx, |page, _| page.adding.clone()),
            Some(super::AddStep::Ssh)
        );
        page.update(cx, |page, cx| {
            page.adding = None;
            cx.notify();
        });
        cx.simulate_resize(size(px(700.), px(1200.)));
        cx.run_until_parked();
        let hub = cx.debug_bounds("connection-hub").expect("stacked hub");
        let phone = cx
            .debug_bounds("connection-device-phone")
            .expect("stacked phone");
        assert!(hub.bottom() <= phone.top());
    }
}
