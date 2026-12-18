use gpui::App;
use minicode_minibot_logic::rules::machines::{machine_notice, machine_service};

use crate::live::Status;
use minibot_native::machine_services::MachineServices;
use minibot_native::machines::service_info;

pub fn visible(status: &Status, cx: &App) -> bool {
    let refusal = match status {
        Status::Failed { reason, .. } => Some(reason.as_str()),
        _ => None,
    };
    let Some(services) = cx.try_global::<MachineServices>() else {
        return machine_notice(None, refusal).is_some();
    };
    let controller = services.local.read(cx);
    let info = controller.info.as_ref().map(service_info);
    let service = machine_service(info.as_ref(), controller.busy.map(|busy| busy.as_str()));
    machine_notice(service.as_ref(), refusal).is_some()
}
