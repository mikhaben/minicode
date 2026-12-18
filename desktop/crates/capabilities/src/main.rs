mod scan;

use std::path::PathBuf;

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let mut root = None;
    let mut out = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--root" => root = args.next().map(PathBuf::from),
            "--out" => out = args.next().map(PathBuf::from),
            _ => {
                return Err(format!(
                    "unknown argument {arg}; use --root <repo> --out <json>"
                ));
            }
        }
    }
    let root = root.ok_or("missing --root <repo>")?;
    let out = out.ok_or("missing --out <json>")?;
    let project = scan::Project::read(&root)?;
    let witnesses = project.callers()?;
    std::fs::write(
        &out,
        serde_json::to_vec_pretty(&witnesses).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("capabilities: {error}");
        std::process::exit(1);
    }
}
