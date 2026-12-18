use super::flows::*;
use super::*;

pub(crate) fn serve(state: &str) -> (crate::support::MockServer, MockEndpoint) {
    let server = crate::support::serve_minibot(state);
    let endpoint = MockEndpoint {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    };
    (server, endpoint)
}

pub(crate) fn connect(
    cx: &mut TestAppContext,
    endpoint: MockEndpoint,
) -> (Entity<Live>, tokio::runtime::Runtime) {
    cx.executor().allow_parking();
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let handle = runtime.handle().clone();
    let live = cx.new(|cx| Live::new(Some(endpoint), &handle, cx));
    until(cx, &live, "the open home", open);
    (live, runtime)
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64(bytes: &[u8]) -> String {
    let mut text = String::new();
    for chunk in bytes.chunks(3) {
        let word = chunk.iter().enumerate().fold(0u32, |word, (index, &byte)| {
            word | u32::from(byte) << (16 - 8 * index)
        });
        for index in 0..4 {
            text.push(if index <= chunk.len() {
                char::from(BASE64[(word >> (18 - 6 * index) & 63) as usize])
            } else {
                '='
            });
        }
    }
    text
}

const UPLOAD_CHUNK: usize = 500_000;

#[gpui::test]
fn a_photo_longer_than_one_read_pages_over_the_wire_and_decodes(cx: &mut TestAppContext) {
    let (_server, endpoint) = serve("uncertain");
    let (live, _runtime) = connect(cx, endpoint);
    let bytes = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="840" height="300">{}<rect width="840" height="300" fill="red"/></svg>"#,
        " ".repeat(600_000)
    )
    .into_bytes();
    let size = bytes.len() as u64;
    let blob = uuid::Uuid::new_v4().to_string();
    let uploads: Vec<BlobUploadParams> = bytes
        .chunks(UPLOAD_CHUNK)
        .enumerate()
        .map(|(index, chunk)| BlobUploadParams {
            id: blob.clone(),
            offset: (index * UPLOAD_CHUNK) as u64,
            size,
            name: "wide.svg".into(),
            mime_type: "image/svg+xml".into(),
            data: base64(chunk),
            app: None,
        })
        .collect();
    let read = blob.clone();
    live.update(cx, |live, cx| {
        let Some(Sink::Machines { machines, id }) = &live.sink else {
            panic!("a live machine sink");
        };
        let (machines, machine) = (machines.clone(), id.clone());
        cx.spawn(async move |live, cx| {
            for params in uploads {
                let upload = live
                    .update(cx, |_, cx| {
                        machines
                            .read(cx)
                            .request::<BlobsUpload>(&machine, params, cx)
                    })
                    .expect("the live view");
                upload.await.expect("the mock host takes the chunk");
            }
            let _closed = live.update(cx, |live, cx| live.load_image(&read, size, cx));
        })
        .detach();
    });
    let drawn = until(
        cx,
        &live,
        "the photo read in two pages",
        |live| match live.images.get(&blob) {
            Some(ImageLoad::Ready(image)) => Some((image.width, image.height)),
            Some(ImageLoad::Failed(error)) => panic!("the photo failed: {error}"),
            _ => None,
        },
    );
    assert!(size > 524_286, "one read page holds the whole photo");
    assert_eq!(drawn, (840., 300.));
}

#[gpui::test]
fn a_lost_receipt_reconnects_and_its_retry_lands_once(cx: &mut TestAppContext) {
    let (_server, endpoint) = serve("uncertain");
    let (live, _runtime) = connect(cx, endpoint);
    send(cx, &live, "Did this arrive?");
    until(cx, &live, "the uncertain send", uncertain);
    until(cx, &live, "the reconnected machine", |live| {
        matches!(live.status, Status::Open { .. }).then_some(())
    });
    live.update(cx, |live, cx| live.retry(cx));
    until(
        cx,
        &live,
        "the accepted retry in the resumed feed",
        |live| (live.sending.is_none() && user_texts(live, "Did this arrive?") > 0).then_some(()),
    );
    assert_eq!(
        live.read_with(cx, |live, _| user_texts(live, "Did this arrive?")),
        1
    );
}

#[gpui::test]
fn a_turn_asks_for_approval_finishes_and_a_second_one_stops(cx: &mut TestAppContext) {
    let (_server, endpoint) = serve("approval");
    let (live, _runtime) = connect(cx, endpoint);
    send(cx, &live, "Make the focused change");
    approve_and_finish(cx, &live, "The focused change is complete.");
    send(cx, &live, "Make another change");
    stop_running_turn(cx, &live);
}

#[gpui::test]
fn a_message_sent_while_a_turn_runs_steers_by_the_machine_setting(cx: &mut TestAppContext) {
    let (_server, endpoint) = serve("approval");
    let (live, _runtime) = connect(cx, endpoint);
    send(cx, &live, "Make the focused change");
    until(cx, &live, "a pending approval", waiting_approval);
    until(cx, &live, "the machine's follow-up setting", |live| {
        (live.follow_up == FollowUp::Known(FollowUpBehavior::Steer)).then_some(())
    });
    assert_eq!(
        live.read_with(cx, |live, _| live.send_method()),
        FollowUpMethod::Steer
    );
    send(cx, &live, "Also keep the tests green");
    until(
        cx,
        &live,
        "the steered message in the running turn",
        |live| {
            (live.sending.is_none() && user_texts(live, "Also keep the tests green") == 1)
                .then_some(())
        },
    );
    stop_running_turn(cx, &live);
}
