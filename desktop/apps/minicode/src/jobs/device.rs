use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, Context, FontWeight, IntoElement, ObjectFit, RenderImage, SharedString, Task, div,
    prelude::*, px,
};
use minicode_connection::minicode_protocol::jobs::{
    DeviceActionKind, DeviceActionParams, DeviceActiveParams, DeviceCloseParams, DeviceLeaseInfo,
    DevicesAction, DevicesActive, DevicesClose, Job, JobRole,
};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::badge::{Badge, BadgeTone};
use minicode_ui::controls::section_label;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::photos::{decoded_img, rgba_to_render_image};
use minicode_ui::type_scale::{PX_12, TypeScaled};
use minicode_ui::{Button, theme};

use super::view::JobsView;
use crate::machine::Machine;

pub const DEVICE_SCREENSHOT_REFRESH_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Clone)]
pub struct DeviceShot {
    pub image: Arc<RenderImage>,
    pub bytes: u64,
}

pub struct DevicePreview {
    active: Vec<DeviceLeaseInfo>,
    screenshots: HashMap<String, DeviceShot>,
    visible: bool,
    in_flight: bool,
    error: Option<String>,
    poll_task: Option<Task<()>>,
    close_task: Option<Task<()>>,
}

impl Default for DevicePreview {
    fn default() -> Self {
        Self {
            active: Vec::new(),
            screenshots: HashMap::new(),
            visible: true,
            in_flight: false,
            error: None,
            poll_task: None,
            close_task: None,
        }
    }
}

pub fn decode_png_screenshot(png_base64: &str) -> Result<Arc<RenderImage>, String> {
    let bytes = minicode_ui::feed_links::decode_base64(png_base64)
        .ok_or_else(|| "invalid screenshot base64".to_owned())?;
    let decoded = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
        .map_err(|error| format!("cannot decode PNG screenshot: {error}"))?;
    Ok(rgba_to_render_image(decoded.to_rgba8()))
}

impl DevicePreview {
    pub fn start(&mut self, machine: Machine, cx: &mut Context<JobsView>) {
        if !self.visible {
            self.poll_task = None;
            return;
        }
        if self.poll_task.is_some() {
            return;
        }
        self.poll_task = Some(cx.spawn(async move |view, cx| {
            loop {
                let should_poll = view
                    .update(cx, |view, _| {
                        if !view.device_preview.visible || view.device_preview.in_flight {
                            return false;
                        }
                        view.device_preview.in_flight = true;
                        true
                    })
                    .unwrap_or(false);
                if !should_poll {
                    return;
                }

                let active_fut = cx.update(|cx| {
                    machine.request::<DevicesActive>(DeviceActiveParams { app: None }, cx)
                });
                let active_res = match active_fut {
                    Ok(fut) => fut.await,
                    Err(_) => return,
                };
                let handles_to_capture: Vec<String> =
                    match view.update(cx, |view, cx| match active_res {
                        Ok(res) => {
                            let valid: std::collections::HashSet<&str> =
                                res.devices.iter().map(|d| d.handle.as_str()).collect();
                            view.device_preview
                                .screenshots
                                .retain(|h, _| valid.contains(h.as_str()));
                            let handles: Vec<String> =
                                res.devices.iter().map(|d| d.handle.clone()).collect();
                            view.device_preview.active = res.devices;
                            view.device_preview.error = None;
                            cx.notify();
                            handles
                        }
                        Err(error) => {
                            view.device_preview.error = Some(error.to_string());
                            cx.notify();
                            Vec::new()
                        }
                    }) {
                        Ok(handles) => handles,
                        Err(_) => return,
                    };

                for handle in handles_to_capture {
                    let still_visible = view
                        .update(cx, |view, _| view.device_preview.visible)
                        .unwrap_or(false);
                    if !still_visible {
                        let _ = view.update(cx, |view, _| {
                            view.device_preview.in_flight = false;
                        });
                        return;
                    }
                    let shot_fut = cx.update(|cx| {
                        machine.request::<DevicesAction>(
                            DeviceActionParams {
                                app: None,
                                device: handle.clone(),
                                action: DeviceActionKind::Screenshot,
                            },
                            cx,
                        )
                    });
                    let shot_res = match shot_fut {
                        Ok(fut) => fut.await,
                        Err(_) => return,
                    };
                    if let Ok(res) = shot_res
                        && let Some(b64) = res.png_base64
                    {
                        let byte_count = res.bytes.unwrap_or(0);
                        let decoded = cx
                            .background_executor()
                            .spawn(async move { decode_png_screenshot(&b64) })
                            .await;
                        if view
                            .update(cx, |view, cx| {
                                if !view.device_preview.visible {
                                    return;
                                }
                                if let Ok(image) = decoded {
                                    view.device_preview.screenshots.insert(
                                        handle.clone(),
                                        DeviceShot {
                                            image,
                                            bytes: byte_count,
                                        },
                                    );
                                    view.device_preview.error = None;
                                    cx.notify();
                                }
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                }

                let keep_going = view
                    .update(cx, |view, _| {
                        view.device_preview.in_flight = false;
                        view.device_preview.visible
                    })
                    .unwrap_or(false);
                if !keep_going {
                    return;
                }
                cx.background_executor()
                    .timer(DEVICE_SCREENSHOT_REFRESH_INTERVAL)
                    .await;
            }
        }));
    }

    pub fn set_visible(&mut self, visible: bool, machine: Machine, cx: &mut Context<JobsView>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if !visible {
            self.poll_task = None;
            self.in_flight = false;
        } else {
            self.start(machine, cx);
        }
        cx.notify();
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn close_device(&mut self, handle: String, machine: Machine, cx: &mut Context<JobsView>) {
        let req = machine.request::<DevicesClose>(
            DeviceCloseParams {
                app: None,
                device: handle.clone(),
            },
            cx,
        );
        self.close_task = Some(cx.spawn(async move |view, cx| {
            let result = req.await;
            let _ = view.update(cx, |view, cx| {
                match result {
                    Ok(_) => {
                        view.device_preview.active.retain(|d| d.handle != handle);
                        view.device_preview.screenshots.remove(&handle);
                        view.device_preview.error = None;
                    }
                    Err(error) => {
                        view.device_preview.error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub fn device_for_machine(&self, env_id: Option<&str>) -> Option<&DeviceLeaseInfo> {
        self.active
            .iter()
            .find(|lease| lease.machine_id.as_deref() == env_id)
    }

    pub fn device_for_job(&self, job: &Job) -> Option<&DeviceLeaseInfo> {
        if let Some(sid) = job.session_id.as_deref()
            && let Some(found) = self.active.iter().find(|lease| lease.session_id == sid)
        {
            return Some(found);
        }
        let target_env = if job.role == JobRole::Origin {
            job.machine_id.as_deref()
        } else {
            None
        };
        self.device_for_machine(target_env)
    }

    #[cfg(test)]
    pub(crate) fn set_test_device(&mut self, lease: DeviceLeaseInfo, png_base64: Option<&str>) {
        if let Some(b64) = png_base64
            && let Ok(image) = decode_png_screenshot(b64)
        {
            self.screenshots.insert(
                lease.handle.clone(),
                DeviceShot {
                    image,
                    bytes: b64.len() as u64,
                },
            );
        }
        self.active.retain(|d| d.handle != lease.handle);
        self.active.push(lease);
    }
}

impl JobsView {
    pub(super) fn render_machine_device_pill(
        &self,
        env_id: Option<&str>,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let lease = self.device_preview.device_for_machine(env_id)?;
        let look = *theme(cx);
        let close_handle = lease.handle.clone();
        let shot = self.device_preview.screenshots.get(&lease.handle);
        Some(
            div()
                .id(SharedString::from(format!(
                    "jobs-machine-dev-{}",
                    lease.handle
                )))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(RADIUS_DESKTOP.sm)
                .bg(look.fill_subtle)
                .px_3()
                .py(px(4.))
                .text_step(PX_12)
                .children(shot.map(|s| {
                    decoded_img(s.image.clone())
                        .w(px(28.))
                        .h(px(44.))
                        .rounded(RADIUS_DESKTOP.sm)
                        .object_fit(ObjectFit::Contain)
                }))
                .child(Icon::new(HugeIcon::Laptop, px(13.), look.text_tertiary))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(look.text)
                                .child(lease.name.clone()),
                        )
                        .child(
                            div()
                                .text_color(look.text_tertiary)
                                .child(format!("Session {}", lease.session_id)),
                        ),
                )
                .child(
                    Button::ghost(
                        SharedString::from(format!("jobs-device-close-pill-{}", lease.handle)),
                        "Close",
                    )
                    .danger(true)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        let machine = view.machine.clone();
                        view.device_preview
                            .close_device(close_handle.clone(), machine, cx);
                    })),
                )
                .into_any_element(),
        )
    }

    pub(super) fn render_job_device_panel(
        &self,
        job: &Job,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let lease = self.device_preview.device_for_job(job)?;
        let look = *theme(cx);
        let close_handle = lease.handle.clone();
        let shot = self.device_preview.screenshots.get(&lease.handle);
        let machine_name = lease
            .machine_name
            .clone()
            .unwrap_or_else(|| "This Mac".to_owned());

        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(section_label("Simulator", cx))
                .child(
                    div()
                        .flex()
                        .items_start()
                        .justify_between()
                        .gap(px(12.))
                        .rounded(RADIUS_DESKTOP.sm)
                        .bg(look.fill_subtle)
                        .p_3()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .text_step(PX_12)
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(look.text)
                                                .child(lease.name.clone()),
                                        )
                                        .child(
                                            Badge::new(
                                                SharedString::from(format!(
                                                    "jobs-device-badge-{}",
                                                    lease.handle
                                                )),
                                                machine_name,
                                            )
                                            .tone(BadgeTone::Ok),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_step(PX_12)
                                        .text_color(look.text_tertiary)
                                        .child(format!("Held by session {}", lease.session_id)),
                                )
                                .child(
                                    Button::secondary(
                                        SharedString::from(format!(
                                            "jobs-device-close-{}",
                                            lease.handle
                                        )),
                                        "Close",
                                    )
                                    .danger(true)
                                    .on_click(cx.listener(
                                        move |view, _, _, cx| {
                                            let machine = view.machine.clone();
                                            view.device_preview.close_device(
                                                close_handle.clone(),
                                                machine,
                                                cx,
                                            );
                                        },
                                    )),
                                ),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!(
                                    "jobs-device-shot-{}",
                                    lease.handle
                                )))
                                .w(px(180.))
                                .min_h(px(120.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(RADIUS_DESKTOP.sm)
                                .bg(look.bg)
                                .child(if let Some(shot) = shot {
                                    decoded_img(shot.image.clone())
                                        .w(px(180.))
                                        .max_h(px(320.))
                                        .object_fit(ObjectFit::Contain)
                                        .into_any_element()
                                } else {
                                    div()
                                        .text_step(PX_12)
                                        .text_color(look.text_tertiary)
                                        .child("Waiting for screenshot")
                                        .into_any_element()
                                }),
                        ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::{ImageFormat, Rgba, RgbaImage};
    use minicode_connection::minicode_protocol::AppId;
    use minicode_connection::minicode_protocol::jobs::{
        DeviceLeaseInfo, Job, JobBatteryState, JobRole, JobStatus, JobsActiveState,
    };

    use super::{DEVICE_SCREENSHOT_REFRESH_INTERVAL, decode_png_screenshot};

    fn encode_base64(input: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
        for chunk in input.chunks(3) {
            let b0 = chunk[0] as u32;
            let b1 = *chunk.get(1).unwrap_or(&0) as u32;
            let b2 = *chunk.get(2).unwrap_or(&0) as u32;
            let triple = (b0 << 16) | (b1 << 8) | b2;
            out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
            out.push(if chunk.len() > 1 {
                TABLE[((triple >> 6) & 0x3f) as usize] as char
            } else {
                '='
            });
            out.push(if chunk.len() > 2 {
                TABLE[(triple & 0x3f) as usize] as char
            } else {
                '='
            });
        }
        out
    }

    fn sample_png_base64() -> String {
        let mut img = RgbaImage::new(4, 4);
        for pixel in img.pixels_mut() {
            *pixel = Rgba([32, 140, 240, 255]);
        }
        let mut bytes = Vec::new();
        img.write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .expect("encode png");
        encode_base64(&bytes)
    }

    fn sample_lease() -> DeviceLeaseInfo {
        DeviceLeaseInfo {
            handle: "dev-test-1".to_owned(),
            udid: "SIM-UDID-1".to_owned(),
            name: "iPhone 16 Pro".to_owned(),
            runtime: "com.apple.CoreSimulator.SimRuntime.iOS-18-0".to_owned(),
            machine_id: Some("env-remote".to_owned()),
            machine_name: Some("Other Mac".to_owned()),
            session_id: "sess-1".to_owned(),
            booted_by_us: true,
            opened_at: 1,
            last_activity_at: 2,
        }
    }

    #[test]
    fn recorded_png_decodes_to_render_image() {
        let b64 = sample_png_base64();
        let image = decode_png_screenshot(&b64).expect("valid png must decode");
        assert_eq!(image.size(0).width.0, 4);
        assert_eq!(image.size(0).height.0, 4);
    }

    #[gpui::test]
    fn device_preview_renders_screenshot_closes_and_stops_polling_when_hidden(
        cx: &mut gpui::TestAppContext,
    ) {
        let fixture = crate::settings::flow_tests::Fixture::new(cx);
        let (view, cx) =
            cx.add_window_view(|_, cx| crate::jobs::JobsView::new(fixture.machine.clone(), cx));
        let job = Job {
            id: "job-sim-1".to_owned(),
            seq: 1,
            role: JobRole::Origin,
            app: AppId::MINICODE,
            machine_id: Some("env-remote".to_owned()),
            machine_name: Some("Other Mac".to_owned()),
            origin_env: None,
            session_id: Some("sess-1".to_owned()),
            project_id: Some("proj-1".to_owned()),
            cwd: "/tmp/repo".to_owned(),
            rel_dir: None,
            title: "ios sim check".to_owned(),
            locks: vec![],
            timeout_ms: None,
            max_wait_ms: None,
            commit_sha: Some("abcdef123456".to_owned()),
            status: JobStatus::Running,
            queue_position: None,
            outcome: None,
            owner: None,
            process: None,
            detached: false,
            stop_requested: None,
            log_bytes: 0,
            files_count: 0,
            files: vec![],
            created_at: 1,
            queued_at: Some(1),
            started_at: Some(2),
            ended_at: None,
            updated_at: 2,
        };
        let state = JobsActiveState {
            slots: 2,
            slots_configured: Some(2),
            paused: false,
            running: vec![job],
            queued: vec![],
            recent: vec![],
            other_apps_running: 0,
            other_apps_queued: 0,
            battery_blocked: None,
            battery: JobBatteryState::None,
            slot_blocked_reason: None,
            update_reserved: false,
            accept_remote: false,
            accept_simulators: false,
            remote_machines: vec![],
        };
        let png_b64 = sample_png_base64();
        view.update(cx, |view, cx| {
            view.apply_active_state(state, cx);
            view.device_preview
                .set_test_device(sample_lease(), Some(&png_b64));
            view.select_job("job-sim-1".to_owned(), cx);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("jobs-device-shot-dev-test-1").is_some(),
            "recorded simulator screenshot must render in job detail"
        );

        view.update(cx, |view, cx| {
            let machine = view.machine.clone();
            view.device_preview.set_visible(false, machine, cx);
        });
        cx.run_until_parked();
        let active_before = fixture.calls("devices.active").len();
        let action_before = fixture.calls("devices.action").len();
        cx.executor()
            .advance_clock(DEVICE_SCREENSHOT_REFRESH_INTERVAL * 5);
        cx.run_until_parked();
        assert_eq!(
            fixture.calls("devices.active").len(),
            active_before,
            "hidden device view must not keep polling devices.active"
        );
        assert_eq!(
            fixture.calls("devices.action").len(),
            action_before,
            "hidden device view must not keep requesting screenshots"
        );

        minicode_ui::settled::click(cx, "jobs-device-close-dev-test-1");
        crate::settings::flow_tests::until(cx, "devices.close reaches wire", |_| {
            !fixture.calls("devices.close").is_empty()
        });
        assert_eq!(
            fixture.calls("devices.close")[0]["params"]["device"],
            "dev-test-1"
        );
    }

    #[gpui::test]
    fn device_preview_never_overlaps_slow_screenshot_requests(cx: &mut gpui::TestAppContext) {
        let fixture = crate::settings::flow_tests::Fixture::new(cx);
        let faults = fixture.faults();
        faults.send(serde_json::json!({"action": "hold", "method": "devices.active"}));
        let (view, cx) =
            cx.add_window_view(|_, cx| crate::jobs::JobsView::new(fixture.machine.clone(), cx));
        cx.run_until_parked();

        crate::settings::flow_tests::until(cx, "first devices.active sent", |_| {
            !fixture.calls("devices.active").is_empty()
        });
        assert_eq!(fixture.calls("devices.active").len(), 1);
        cx.executor()
            .advance_clock(DEVICE_SCREENSHOT_REFRESH_INTERVAL * 4);
        cx.run_until_parked();
        assert_eq!(
            fixture.calls("devices.active").len(),
            1,
            "a slow answer must never trigger a second overlapping poll request"
        );
        faults.send(serde_json::json!({"action": "release", "method": "devices.active"}));
        drop(view);
    }
}
