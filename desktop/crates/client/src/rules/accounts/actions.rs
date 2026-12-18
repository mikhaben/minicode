use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PickerRow {
    pub place: LoginPlace,
    pub detail: String,
}

fn chats(count: u32) -> String {
    format!("{count} running chat{}", if count == 1 { "" } else { "s" })
}

pub fn account_picker_rows(
    view: &ProviderLogins,
    login: &LoginView,
    action: PlaceAction,
    snapshot: Option<&AccountsSnapshot>,
) -> Vec<PickerRow> {
    if action != PlaceAction::Park && refresh_unresolved(login.status) {
        return Vec::new();
    }
    let behind = if login.kind == LoginKind::Oauth {
        places_behind_token(&login.id, &login.place_ids, &view.places)
    } else {
        Vec::new()
    };
    view.places
        .iter()
        .filter(|place| {
            let unavailable = place.unavailable.is_some()
                || snapshot.is_some_and(|snapshot| {
                    snapshot
                        .places
                        .iter()
                        .find(|item| item.id == place.id)
                        .is_some_and(|item| item.unavailable.is_some())
                });
            if unavailable {
                return false;
            }
            if action == PlaceAction::Park {
                return login.place_ids.contains(&place.id) && !behind.contains(&place.id);
            }
            behind.is_empty()
                && !login.place_ids.contains(&place.id)
                && !(login.kind == LoginKind::Token && place.harness.as_str() == "pi")
        })
        .map(|place| {
            let holder = view.logins.iter().find(|other| {
                place
                    .login
                    .as_ref()
                    .is_some_and(|held| held.account_id == other.id)
            });
            let first = holder.map_or_else(
                || "No login here".to_owned(),
                |holder| {
                    format!(
                        "{} is active here",
                        holder.display_name(view.provider.as_str())
                    )
                },
            );
            let detail = if place.live_sessions > 0 {
                format!("{first} · {}", chats(place.live_sessions))
            } else {
                first
            };
            PickerRow {
                place: place.clone(),
                detail,
            }
        })
        .collect()
}

pub fn account_destinations(
    view: &ProviderLogins,
    login: &LoginView,
    snapshot: Option<&AccountsSnapshot>,
) -> Vec<PickerRow> {
    account_picker_rows(view, login, PlaceAction::Move, snapshot)
}

pub fn account_place_action(
    view: &ProviderLogins,
    login: &LoginView,
    snapshot: Option<&AccountsSnapshot>,
) -> Option<PlaceAction> {
    if account_destinations(view, login, snapshot).is_empty() {
        return None;
    }
    if login.place_ids.is_empty() || login.kind == LoginKind::Token {
        return Some(PlaceAction::Activate);
    }
    (view.provider != LoginProvider::Opencode).then_some(PlaceAction::Move)
}

fn own_login_elsewhere(view: &ProviderLogins, login: &LoginView, place_id: &str) -> bool {
    view.logins.iter().any(|other| {
        other.id != login.id
            && other.kind != LoginKind::Token
            && other.place_ids.iter().any(|id| id == place_id)
    })
}

pub fn account_park_text(view: &ProviderLogins, login: &LoginView, place_id: &str) -> String {
    let Some(place) = view.places.iter().find(|place| place.id == place_id) else {
        return String::new();
    };
    let title = harness_title_text(place.harness.as_str());
    if login.kind == LoginKind::Token && own_login_elsewhere(view, login, place_id) {
        format!("{title} returns to its own login.")
    } else {
        format!("Leaves {title} without a login.")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangePreview {
    pub lines: Vec<String>,
    pub sessions: u32,
    pub can_keep_running: bool,
}

pub fn account_change_preview(
    view: &ProviderLogins,
    login: &LoginView,
    place_id: &str,
    action: PlaceAction,
    keep_running: bool,
) -> ChangePreview {
    let Some(place) = view.places.iter().find(|place| place.id == place_id) else {
        return ChangePreview {
            lines: Vec::new(),
            sessions: 0,
            can_keep_running: false,
        };
    };
    let name = |other: &LoginView| other.display_name(view.provider.as_str());
    let mut lines = Vec::new();
    let source: Vec<&LoginPlace> = if action != PlaceAction::Park && login.kind != LoginKind::Token
    {
        view.places
            .iter()
            .filter(|item| login.place_ids.contains(&item.id) && item.id != place_id)
            .collect()
    } else {
        Vec::new()
    };
    let holder = view.logins.iter().find(|other| {
        other.id != login.id
            && place
                .login
                .as_ref()
                .is_some_and(|held| held.account_id == other.id)
    });
    let title = harness_title_text(place.harness.as_str());
    if action == PlaceAction::Park {
        lines.push(account_park_text(view, login, place_id));
    } else if login.kind == LoginKind::Token {
        if let Some(holder) = holder.filter(|holder| holder.kind == LoginKind::Token) {
            lines.push(format!("{} will be parked.", name(holder)));
        }
        lines.push(if own_login_elsewhere(view, login, place_id) {
            format!("{title} keeps its own login behind the setup token.")
        } else {
            format!("{title} will use the setup token.")
        });
    } else {
        let displaced = view.logins.iter().filter(|other| {
            other.id != login.id
                && Some(other.id.as_str()) != holder.map(|holder| holder.id.as_str())
                && other.place_ids.iter().any(|id| id == place_id)
        });
        for other in holder.into_iter().chain(displaced) {
            lines.push(format!("{} will be parked.", name(other)));
        }
    }
    for item in &source {
        lines.push(format!(
            "Leaves {} without a login.",
            harness_title_text(item.harness.as_str())
        ));
    }
    let affected: Vec<&LoginPlace> = source.iter().copied().chain([place]).collect();
    for item in &affected {
        if item.live_sessions == 0 {
            continue;
        }
        let tail = if keep_running {
            format!(
                "will keep running on {} current login.",
                if item.live_sessions == 1 {
                    "its"
                } else {
                    "their"
                }
            )
        } else {
            "will stop.".to_owned()
        };
        lines.push(format!(
            "{} in {} {tail}",
            chats(item.live_sessions),
            harness_title_text(item.harness.as_str())
        ));
    }
    ChangePreview {
        lines,
        sessions: affected.iter().map(|item| item.live_sessions).sum(),
        can_keep_running: keeps_running(view.provider, action, login, place),
    }
}
