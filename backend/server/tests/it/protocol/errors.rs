use minicode_kernel::LimitExceeded;
use minicode_kernel::error::BackendError;
use minicode_kernel::error::ErrorCode;
use minicode_kernel::error::LimitInfo;
use serde_json::json;

#[test]
fn code_serializes_as_a_plain_string() {
    assert_eq!(
        serde_json::to_value(ErrorCode::InteractionRequired).unwrap(),
        json!("interaction_required")
    );
    let codes = [
        (ErrorCode::BadRequest, "bad_request"),
        (ErrorCode::Forbidden, "forbidden"),
        (ErrorCode::NotFound, "not_found"),
        (ErrorCode::Conflict, "conflict"),
        (ErrorCode::Busy, "busy"),
        (ErrorCode::LimitExceeded, "limit_exceeded"),
        (ErrorCode::Unsupported, "unsupported"),
        (ErrorCode::Unavailable, "unavailable"),
        (ErrorCode::Timeout, "timeout"),
        (ErrorCode::Cancelled, "cancelled"),
        (ErrorCode::InteractionRequired, "interaction_required"),
        (ErrorCode::Internal, "internal"),
    ];
    for (code, text) in codes {
        assert_eq!(serde_json::to_value(code).unwrap(), json!(text));
        assert_eq!(
            serde_json::from_value::<ErrorCode>(json!(text)).unwrap(),
            code
        );
    }
}

#[test]
fn absent_optionals_are_omitted() {
    let error = BackendError::new(ErrorCode::Busy, "an update is reserved")
        .with_reason("update_reserved")
        .retryable();
    assert_eq!(
        serde_json::to_value(&error).unwrap(),
        json!({
            "code": "busy",
            "reason": "update_reserved",
            "message": "an update is reserved",
            "retryable": true,
            "uncertain": false,
        })
    );
    assert_eq!(
        serde_json::to_value(BackendError::new(ErrorCode::Internal, "x").uncertain()).unwrap(),
        json!({ "code": "internal", "message": "x", "retryable": false, "uncertain": true })
    );
}

#[test]
fn limit_renders_name_max_and_actual() {
    let error = BackendError::limit(
        LimitExceeded {
            name: "entries",
            limit: 500,
            actual: 501,
        },
        "too many entries:",
    );
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert_eq!(
        error.message,
        "too many entries: entries=500, asked for 501"
    );
    assert_eq!(error.to_string(), error.message);
    assert_eq!(
        error.limit.as_deref(),
        Some(&LimitInfo {
            name: "entries".to_owned(),
            max: 500,
            actual: 501,
        })
    );
    assert_eq!(
        serde_json::to_value(&error).unwrap()["limit"],
        json!({ "name": "entries", "max": 500, "actual": 501 })
    );
}
