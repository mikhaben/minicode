use std::fs::File;
use tokio_util::sync::CancellationToken;

use minicode_kernel::build_order::BuildOrder;
use minicode_kernel::error::{BackendError, ErrorCode};
pub(crate) use minicode_platform::payload::members;
use minicode_platform::payload::{HOST_DATA_DIR as REMOTE_BASE, HOST_FILE, VERSION};
use minicode_platform::service::shell_quote;

const PROBE_MARKER: &str = "minicode-setup-probe:1";
const INSTALLED_BEGIN: &str = "minicode-setup-installed-begin";
const INSTALLED_END: &str = "minicode-setup-installed-end";
const LAUNCHER_PRESENT: &str = "minicode-setup-launcher:1";

pub(crate) const INSTALLING_MARKER: &str = "minicode-setup: installing";

pub struct PreparedArchive {
    pub file: File,
    pub target: String,
    pub build_id: String,
}

pub trait PayloadSource: Send + Sync {
    fn build_id(&self) -> Result<String, BackendError>;

    fn order(&self) -> BuildOrder;

    fn prepare(
        &self,
        target: &str,
        cancel: &CancellationToken,
    ) -> Result<PreparedArchive, BackendError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Probed {
    pub target: String,
    pub installed_build: Option<String>,
    pub launcher: bool,
}

pub fn probe_script() -> String {
    format!(
        "set -eu\n\
         LC_ALL=C\n\
         export LC_ALL\n\
         printf '%s\\n' {marker}\n\
         uname -sm\n\
         BASE=\"$HOME/{REMOTE_BASE}\"\n\
         RUNTIME=\"$BASE/current\"\n\
         if [ -f \"$RUNTIME/{VERSION}\" ] && [ ! -L \"$RUNTIME/{VERSION}\" ]; then\n\
         printf '\\n%s\\n' {begin}\n\
         cat \"$RUNTIME/{VERSION}\"\n\
         printf '\\n%s\\n' {end}\n\
         fi\n\
         if [ -f \"$BASE/bin/{HOST_FILE}\" ] && [ -x \"$BASE/bin/{HOST_FILE}\" ]; then\n\
         printf '%s\\n' {launcher}\n\
         fi\n",
        marker = shell_quote(PROBE_MARKER),
        begin = shell_quote(INSTALLED_BEGIN),
        end = shell_quote(INSTALLED_END),
        launcher = shell_quote(LAUNCHER_PRESENT),
    )
}

pub(crate) fn parse_probe(stdout: &[u8]) -> Result<Probed, BackendError> {
    let text = String::from_utf8_lossy(stdout);
    let mut lines = text.lines().skip_while(|line| line.trim() != PROBE_MARKER);
    let unreadable = || {
        BackendError::new(
            ErrorCode::Unavailable,
            "The remote machine's shell didn't print what Minicode Host asked for",
        )
        .with_reason("probe_unreadable")
    };
    if lines.next().is_none() {
        return Err(unreadable());
    }
    let uname = lines.next().ok_or_else(unreadable)?;
    let mut words = uname.split_whitespace();
    let (Some(system), Some(machine)) = (words.next(), words.next()) else {
        return Err(unreadable());
    };
    let target = minicode_platform::payload::target_for_platform(system, machine)?;
    let rest: Vec<&str> = lines.collect();
    let installed_build = rest
        .iter()
        .position(|line| line.trim() == INSTALLED_BEGIN)
        .and_then(|begin| {
            let end = rest[begin + 1..]
                .iter()
                .position(|line| line.trim() == INSTALLED_END)?;
            let json = rest[begin + 1..begin + 1 + end].join("\n");
            let value: serde_json::Value = serde_json::from_str(json.trim()).ok()?;
            value
                .get("buildId")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        });
    let launcher = rest.iter().any(|line| line.trim() == LAUNCHER_PRESENT);
    Ok(Probed {
        target: target.name.to_owned(),
        installed_build,
        launcher,
    })
}

pub(crate) fn stage_path(stage: &str) -> String {
    format!("~/{REMOTE_BASE}/{stage}")
}

fn preamble() -> String {
    format!(
        "set -eu\n\
         umask 077\n\
         LC_ALL=C\n\
         export LC_ALL\n\
         fail() {{ printf 'minicode-setup: %s\\n' \"$1\" >&2; exit 1; }}\n\
         BASE=\"$HOME/{REMOTE_BASE}\"\n\
         [ ! -L \"$BASE\" ] || fail 'the data directory ~/{REMOTE_BASE} is a symbolic link'\n"
    )
}

pub(crate) fn installed_script(build_id: &str, user: bool, expected: Option<&str>) -> String {
    format!(
        "{preamble}\
         printf '%s\\n' {marker} >&2\n\
         exec \"$BASE/bin/{HOST_FILE}\" service install --expect-build {build} {flags}\n",
        preamble = preamble(),
        marker = shell_quote(INSTALLING_MARKER),
        build = shell_quote(build_id),
        flags = install_flags(user, expected),
    )
}

pub(crate) fn receiver_script(
    target: &str,
    build_id: &str,
    stage: &str,
    user: bool,
    expected: Option<&str>,
) -> String {
    let members = members(target);
    let count = members.len();
    let names: Vec<String> = members.iter().map(|name| shell_quote(name)).collect();
    let names = names.join(" ");
    let prepare_base = if expected.is_some() {
        String::new()
    } else {
        format!(
            "mkdir -p \"$BASE\"\n\
         [ ! -L \"$BASE\" ] || fail 'the data directory ~/{REMOTE_BASE} is a symbolic link'\n\
         chmod 700 \"$BASE\"\n"
        )
    };
    format!(
        "{preamble}\
         unset TAR_OPTIONS TAR_READER_OPTIONS TAR_WRITER_OPTIONS TAPE\n\
         {prepare_base}\
         STAGE=\"$BASE/\"{stage}\n\
         mkdir \"$STAGE\"\n\
         trap 'rm -rf \"$STAGE\"' EXIT\n\
         trap 'exit 129' HUP\n\
         trap 'exit 130' INT\n\
         trap 'exit 143' TERM\n\
         mkdir \"$STAGE/scratch\" \"$STAGE/payload\"\n\
         ARCHIVE=\"$STAGE/scratch/payload.tar\"\n\
         cat > \"$ARCHIVE\"\n\
         if tar --version 2>/dev/null | head -n 1 | grep -q 'GNU tar'; then\n\
         TAR=gnu\n\
         elif tar --version 2>/dev/null | head -n 1 | grep -q 'bsdtar'; then\n\
         TAR=bsd\n\
         else\n\
         fail 'the remote tar is neither GNU tar nor bsdtar; install one of them and set the machine up again'\n\
         fi\n\
         if [ \"$TAR\" = gnu ]; then\n\
         tar --quoting-style=escape -tf \"$ARCHIVE\" > \"$STAGE/scratch/names\"\n\
         tar --quoting-style=escape -tvf \"$ARCHIVE\" > \"$STAGE/scratch/verbose\"\n\
         else\n\
         tar -tf \"$ARCHIVE\" > \"$STAGE/scratch/names\"\n\
         tar -tvf \"$ARCHIVE\" > \"$STAGE/scratch/verbose\"\n\
         fi\n\
         printf '%s\\n' {names} | sort > \"$STAGE/scratch/expected\"\n\
         sort \"$STAGE/scratch/names\" > \"$STAGE/scratch/listed\"\n\
         cmp -s \"$STAGE/scratch/expected\" \"$STAGE/scratch/listed\" || fail 'the uploaded archive does not hold exactly the payload files'\n\
         ENTRIES=$(grep -c '' \"$STAGE/scratch/verbose\" || true)\n\
         [ \"$ENTRIES\" = {count} ] || fail 'the uploaded archive does not hold exactly {count} entries'\n\
         if grep -q -v '^-' \"$STAGE/scratch/verbose\"; then fail 'the uploaded archive holds an entry that is not a regular file'; fi\n\
         if grep -q -e ' link to ' -e ' -> ' \"$STAGE/scratch/verbose\"; then fail 'the uploaded archive holds a link'; fi\n\
         tar -x --no-same-owner --no-same-permissions -f \"$ARCHIVE\" -C \"$STAGE/payload\" {names}\n\
         rm -rf \"$STAGE/scratch\"\n\
         for DIR in \"$STAGE/payload\" \"$STAGE/payload/\"{target_dir}; do\n\
         if [ -L \"$DIR\" ] || [ ! -d \"$DIR\" ]; then fail 'the uploaded payload is missing a folder'; fi\n\
         done\n\
         for NAME in {names}; do\n\
         if [ -L \"$STAGE/payload/$NAME\" ] || [ ! -f \"$STAGE/payload/$NAME\" ]; then fail \"the uploaded $NAME is not a regular file\"; fi\n\
         done\n\
         printf '%s\\n' {marker} >&2\n\
         STATUS=0\n\
         \"$STAGE/payload/\"{host} service install --expect-build {build} {flags} || STATUS=$?\n\
         exit \"$STATUS\"\n",
        preamble = preamble(),
        stage = shell_quote(stage),
        names = names,
        target_dir = shell_quote(target),
        marker = shell_quote(INSTALLING_MARKER),
        host = shell_quote(&format!("{target}/{HOST_FILE}")),
        build = shell_quote(build_id),
        flags = install_flags(user, expected),
    )
}

fn install_flags(user: bool, expected: Option<&str>) -> String {
    let flags = if user {
        "--replace-other-generation --interrupt-work --allow-unordered"
    } else {
        "--replace-other-generation"
    };
    expected.map_or_else(
        || flags.to_owned(),
        |id| format!("{flags} --expect-environment {}", shell_quote(id)),
    )
}

pub(crate) fn remote_error(stderr: &str) -> Option<BackendError> {
    stderr
        .lines()
        .rev()
        .find_map(|line| serde_json::from_str::<BackendError>(line.trim()).ok())
}

pub(crate) fn reached_install(stderr: &str) -> bool {
    stderr.lines().any(|line| line.trim() == INSTALLING_MARKER)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intel_mac_probe_is_unsupported() {
        for machine in ["x86_64", "amd64"] {
            let error =
                parse_probe(format!("minicode-setup-probe:1\nDarwin {machine}\n").as_bytes())
                    .unwrap_err();
            assert_eq!(error.code, ErrorCode::Unsupported);
            assert_eq!(error.reason.as_deref(), Some("platform_unsupported"));
            assert!(error.message.contains(&format!("Darwin-{machine}")));
            assert!(
                error
                    .message
                    .contains("darwin-arm64, linux-x64, linux-arm64")
            );
        }
    }
}
