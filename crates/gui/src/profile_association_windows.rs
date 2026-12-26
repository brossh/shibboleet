//! Opens `.vssh` files with Shibboleet, for the current user only.

use platform::registry;

const PROG_ID: &str = "BroSSH.Profile";
const EXTENSION: &str = ".vssh";

/// Register in the background. An existing handler is kept unless
/// `force_default` says the user asked for this.
pub fn start(force_default: bool) {
    std::thread::spawn(move || match current_command().and_then(|command| register(CLASSES, &command, force_default)) {
        Ok(summary) => log::info!("Profile association: {summary}"),
        Err(error) => log::warn!("Profile association: {error}"),
    });
}

pub fn integrate() -> Result<(), String> {
    let summary = register(CLASSES, &current_command()?, true)?;
    log::info!("Profile association: {summary}");
    Ok(())
}

const CLASSES: &str = "Software\\Classes";

fn current_command() -> Result<String, String> {
    let executable = std::env::current_exe().map_err(|e| e.to_string())?;
    executable.to_str().map(str::to_owned).ok_or_else(|| "executable path is not Unicode".into())
}

fn register(classes: &str, executable: &str, force: bool) -> Result<String, String> {
    let fail = |error: std::io::Error| error.to_string();
    let class = format!("{classes}\\{PROG_ID}");
    let mut changed = registry::set(&class, "", "Shibboleet sealed profile").map_err(fail)?;
    changed |= registry::set(&format!("{class}\\DefaultIcon"), "", &format!("\"{executable}\",0")).map_err(fail)?;
    changed |= registry::set(&format!("{class}\\shell\\open\\command"), "", &format!("\"{executable}\" \"%1\"")).map_err(fail)?;
    let extension = format!("{classes}\\{EXTENSION}");
    changed |= registry::set(&format!("{extension}\\OpenWithProgids"), PROG_ID, "").map_err(fail)?;
    let handler = registry::get(&extension, "").map_err(fail)?.unwrap_or_default();
    let summary = if handler == PROG_ID {
        "Shibboleet is already the default".to_owned()
    } else if handler.is_empty() || force {
        changed |= registry::set(&extension, "", PROG_ID).map_err(fail)?;
        "selected Shibboleet".to_owned()
    } else {
        format!("preserved existing handler {handler}")
    };
    if changed {
        platform::shell::associations_changed();
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_existing_handler_is_replaced_only_when_asked() {
        let classes = format!("Software\\brossh-assoc-test-{}", std::process::id());
        let extension = format!("{classes}\\{EXTENSION}");
        registry::set(&extension, "", "Other.App").unwrap();
        assert!(register(&classes, "C:\\a b\\x.exe", false).unwrap().contains("Other.App"));
        assert_eq!(registry::get(&extension, "").unwrap().as_deref(), Some("Other.App"));
        register(&classes, "C:\\a b\\x.exe", true).unwrap();
        assert_eq!(registry::get(&extension, "").unwrap().as_deref(), Some(PROG_ID));
        let command = registry::get(&format!("{classes}\\{PROG_ID}\\shell\\open\\command"), "").unwrap();
        assert_eq!(command.as_deref(), Some("\"C:\\a b\\x.exe\" \"%1\""));
        registry::delete_tree(&classes).unwrap();
    }
}
