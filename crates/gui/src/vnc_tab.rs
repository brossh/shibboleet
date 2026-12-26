use crate::app::ProfileForm;

const VNC_BASE_PORT: u16 = 5900;

fn vnc_computer(host: String, port: Option<u16>) -> String {
    match port {
        None | Some(22) => host,
        Some(display) if display < 100 => format!("{host}:{}", VNC_BASE_PORT + display),
        Some(port) => format!("{host}:{port}"),
    }
}

fn literal_port(text: &str) -> Option<String> {
    let text = text.trim();
    let (host, port) = text.rsplit_once("::")?;
    let hex_only = host.bytes().all(|b| b.is_ascii_hexdigit());
    if host.is_empty() || hex_only || host.contains([':', '/', '@']) || host.contains(char::is_whitespace) {
        return None;
    }
    let port = port.parse::<u16>().ok().filter(|p| *p > 0)?;
    Some(format!("{host}:{port}"))
}

struct VncPaste {
    computer: Option<String>,
    password: Option<String>,
    host: Option<String>,
}

/// Take over what a copied address, note or file says about this service.
pub fn paste(form: &mut ProfileForm, text: &str) -> bool {
    use vault_core::paste_parser::{parse_connection, Scheme};

    let mut notes: Vec<VncPaste> = Vec::new();
    let parsed = parse_connection(text);
    if let Some(computer) = literal_port(text) {
        notes.push(VncPaste {
            computer: Some(computer),
            password: None,
            host: parsed.host,
        });
    } else if !matches!(parsed.scheme, Some(Scheme::Rdp | Scheme::Telnet))
        && (parsed.host.is_some()
            || parsed.port.is_some()
            || parsed.user.is_some()
            || parsed.password.is_some())
    {
        let computer = parsed.host.clone().map(|host| vnc_computer(host, parsed.port));
        notes.push(VncPaste {
            computer,
            password: parsed.password,
            host: parsed.host,
        });
    } else {
        return false;
    }
    for note in notes {
        let computer_default = form.preferences.vnc.computer == vault_core::VncPreferences::default().computer;
        if form.preferences.vnc.computer.trim().is_empty() || computer_default {
            if let Some(computer) = note.computer {
                form.preferences.vnc.computer = computer;
            }
        }
        if form.vnc_password.is_empty() && !form.vnc_password_stored {
            if let Some(password) = note.password {
                form.vnc_password = password;
            }
        }
        if form.host.trim().is_empty() {
            if let Some(host) = note.host {
                form.host = host;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pasted(text: &str) -> String {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        assert!(paste(&mut form, text));
        form.preferences.vnc.computer
    }

    #[test]
    fn display_numbers_map_to_vnc_ports() {
        assert_eq!(vnc_computer("kvm.lan".into(), Some(1)), "kvm.lan:5901");
        assert_eq!(vnc_computer("kvm.lan".into(), Some(0)), "kvm.lan:5900");
        assert_eq!(vnc_computer("kvm.lan".into(), Some(5902)), "kvm.lan:5902");
        assert_eq!(vnc_computer("kvm.lan".into(), None), "kvm.lan");
        assert_eq!(pasted("vnc://kvm.lan:1"), "kvm.lan:5901");
        assert_eq!(pasted("vnc://kvm.lan:5905"), "kvm.lan:5905");
    }

    #[test]
    fn double_colon_is_a_literal_port() {
        assert_eq!(literal_port("kvm.lan::5999").as_deref(), Some("kvm.lan:5999"));
        assert_eq!(literal_port("kvm.lan::1").as_deref(), Some("kvm.lan:1"));
        assert_eq!(literal_port("fe80::1"), None);
        assert_eq!(literal_port("kvm.lan:1"), None);
        assert_eq!(pasted("kvm.lan::5999"), "kvm.lan:5999");
    }

    #[test]
    fn paste_also_fills_the_address_but_not_the_port_of_ssh() {
        let mut form = ProfileForm::new(&crate::settings::Settings::default());
        assert!(paste(&mut form, "vnc://127.0.0.1:5900"));
        assert_eq!(form.preferences.vnc.computer, "127.0.0.1:5900");
        assert_eq!(form.host, "127.0.0.1");
        assert!(form.port.is_empty());
    }
}
