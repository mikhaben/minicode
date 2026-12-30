pub mod agent_cli;
pub(crate) mod auth;
pub mod checkpoint_gate;
pub(crate) mod daemon;
pub mod transport;

pub use daemon::cli::run as host_cli;
pub use daemon::compose::api_document;
pub use daemon::compose::schemas as module_schemas;
pub use minicode_kernel::env::is_scrubbed;
pub use minicode_kernel::testing::test_mode;
pub use minicode_kernel::{EnvMap, GuardConfig};

pub mod process {
    pub use minicode_platform::process::{
        CommandSpec, HARNESS_NOFILE_ENV, HARNESS_UMASK_ENV, LoginEnvironment, TRACK_INTERVAL,
        command, enter_private_umask, run_guard, spawn, spawn_on_tty,
    };
}

pub mod internals {
    pub mod outbound {
        pub use crate::transport::outbound::{
            CONTROL_BYTES, DEFLATE_THRESHOLD, FrameLane, MOBILE_MULTIPLEXED_PART_BYTES,
            MULTIPLEXED_PART_BYTES, Outbound, Priority, Resume, SubFrame, SubState, Traffic,
            topic_priority,
        };
        pub use crate::transport::subscription::next_local;
    }
    pub mod payload {
        pub use crate::daemon::payload::{install_runtime, read_payload, verify_target};
        pub use crate::daemon::remote_payload::ReleasePayload;
    }

    pub mod auth {
        pub use crate::auth::{AUTH_SCHEMA, DeviceStore, PairingCodes};
        pub use crate::transport::auth::{
            Failures, REFUSALS_RECORDED, TICKET_TTL_MS, Tickets, offered_ticket,
        };
    }

    pub mod compose {
        pub use crate::daemon::adapters::decode_saved_machines;
        pub use crate::daemon::adapters::rotation::SessionRotation;
        pub use crate::daemon::compose::{composed_module_ids, module_ids};
    }

    pub mod cli {
        pub use crate::daemon::cli::{Place, parse_namespace, resolve};
        pub use crate::daemon::endpoint::DataDir;
    }

    pub mod fault {
        pub use crate::daemon::fault::{
            Starts, begin_start, note_failure, read_starts, reset, reset_after_serving,
        };
    }

    pub mod service {
        pub use crate::daemon::service::{
            FORWARD_WITHIN, INSTALL_WITHIN, PRE_WITHIN, RECOVER_WITHIN, left_behind, running_work,
        };
    }

    pub mod listen {
        pub use crate::transport::listen::{HTTP_DRAIN, PeerChecked, serve_tcp};
    }

    pub mod pair {
        pub use crate::daemon::pair::{TailscaleServePlan, tailscale_dns, tailscale_serve_plan};
    }

    pub mod logging {
        pub use crate::daemon::logging::catalog::{EVENTS, EventSpec};
        pub use crate::daemon::logging::{
            FILE_NAME, FIRST_PARTY, FirstParty, Init, Limits, MAX_AGE, PrivateJson, RECORD_BYTES,
            ROTATED_LOGS, Resource, RotatingFile, init, maintain, shutdown,
        };
    }
}
