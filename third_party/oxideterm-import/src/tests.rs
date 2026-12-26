// Part of the BroSSH port of OxideTerm's connection import. See README.md.
// SPDX-License-Identifier: GPL-3.0-only

use std::fs;

use super::*;

fn write(name: &str, content: &str) -> (tempfile::TempDir, PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join(name);
    fs::write(&path, content).unwrap();
    (folder, path)
}

fn read_text(source: Source, name: &str, content: &str) -> Result<Vec<Server>, Error> {
    let (_folder, path) = write(name, content);
    read(source, &path)
}

fn password(server: &Server) -> Option<&str> {
    server.password.as_ref().map(|password| password.as_str())
}

#[test]
fn every_source_is_listed_once_with_a_label_and_a_kind() {
    for (index, source) in Source::ALL.iter().enumerate() {
        assert!(!source.label().is_empty());
        assert!(!source.extensions().is_empty() || source.accepts_folder());
        assert!(!Source::ALL[..index].contains(source));
    }
    assert_eq!(Source::ALL.last(), Some(&Source::Csv));
}

#[test]
fn securecrt_reads_hexadecimal_ports_and_tells_protocols_apart() {
    let folder = tempfile::tempdir().unwrap();
    let lab = folder.path().join("Lab");
    fs::create_dir(&lab).unwrap();
    fs::write(
        lab.join("edge.ini"),
        "S:\"Protocol Name\"=SSH2\r\nS:\"Hostname\"=192.0.2.10\r\nS:\"Username\"=ops\r\nD:\"[SSH2] Port\"=000008ae\r\nD:\"Port\"=00000017\r\nS:\"Identity Filename V2\"=C:\\keys\\edge::rawkey\r\nS:\"Password V2\"=\r\nD:\"Session Password Saved\"=00000000\r\n",
    )
    .unwrap();
    fs::write(
        lab.join("switch.ini"),
        "S:\"Protocol Name\"=Telnet\r\nS:\"Hostname\"=192.0.2.11\r\nD:\"[SSH2] Port\"=00000016\r\nD:\"Port\"=00000017\r\nS:\"Password V2\"=02:0011\r\n",
    )
    .unwrap();
    fs::write(
        lab.join("com.ini"),
        "S:\"Protocol Name\"=Serial\r\nS:\"Hostname\"=x\r\n",
    )
    .unwrap();
    fs::write(
        folder.path().join("__FolderData__.ini"),
        "S:\"Folder List\"=Lab:\r\n",
    )
    .unwrap();

    let servers = read(Source::SecureCrt, folder.path()).unwrap();
    assert_eq!(servers.len(), 2);
    let edge = &servers[0];
    assert_eq!((edge.name.as_str(), edge.port), ("edge", 2222));
    assert_eq!(edge.group.as_deref(), Some("Lab"));
    assert_eq!(edge.key_file.as_deref(), Some(Path::new("C:\\keys\\edge")));
    assert!(!edge.password_unreadable);
    let switch = &servers[1];
    assert_eq!((switch.protocol, switch.port), (Protocol::Telnet, 23));
    assert_eq!(switch.user, None);
    assert!(switch.password_unreadable);
}

#[test]
fn securecrt_xml_keeps_escaped_characters() {
    let servers = read_text(
        Source::SecureCrt,
        "export.xml",
        r#"<VanDyke><key name="Sessions"><key name="R&amp;D"><string name="Protocol Name">SSH2</string><string name="Hostname">192.0.2.1</string><string name="Username">a&amp;b</string><string name="Password V2"/></key></key></VanDyke>"#,
    )
    .unwrap();
    assert_eq!(servers[0].name, "R&D");
    assert_eq!(servers[0].user.as_deref(), Some("a&b"));
    assert!(!servers[0].password_unreadable);
}

#[test]
fn xshell_empty_password_is_not_a_saved_one() {
    let servers = read_text(
        Source::Xshell,
        "a.xsh",
        "[CONNECTION]\nProtocol=TELNET\nHost=192.0.2.5\nPort=2323\n[CONNECTION:AUTHENTICATION]\nPassword=\nUserName=\n",
    )
    .unwrap();
    assert_eq!(
        (servers[0].protocol, servers[0].port),
        (Protocol::Telnet, 2323)
    );
    assert_eq!(
        (servers[0].user.as_deref(), servers[0].password_unreadable),
        (None, false)
    );
}

#[test]
fn termius_groups_and_unreadable_passwords() {
    let servers = read_text(
        Source::Termius,
        "export.json",
        r#"{"hosts":[{"label":"One","address":"one.example.com","group":"Imported","password":""},{"label":"Two","address":"two.example.com","group":"A/B","encryptedPassword":"xx"}]}"#,
    )
    .unwrap();
    assert_eq!(servers[0].group.as_deref(), Some("Imported"));
    assert!(!servers[0].password_unreadable);
    assert_eq!(servers[1].group.as_deref(), Some("A/B"));
    assert!(servers[1].password_unreadable);
}

#[test]
fn electerm_saved_password_is_marked_unreadable() {
    let servers = read_text(
        Source::Electerm,
        "bookmarks.json",
        r#"[{"title":"A","host":"a.example.com","type":"ssh","password":"hidden-sample"},{"title":"B","host":"b.example.com","type":"ssh","password":""}]"#,
    )
    .unwrap();
    assert!(servers[0].password_unreadable && !servers[1].password_unreadable);
    assert!(!format!("{servers:?}").contains("hidden-sample"));
}

#[test]
fn tabby_jump_hosts_keys_and_vault() {
    let servers = read_text(
        Source::Tabby,
        "config.yaml",
        r"
vault: { version: 1 }
profiles:
  - { type: ssh, id: a, name: Outer, options: { host: outer.example.com, user: one } }
  - { type: ssh, id: b, name: Inner, options: { host: inner.example.com, port: 2200, jumpHost: a } }
  - type: ssh
    id: c
    name: Target
    options:
      host: target.example.com
      auth: password
      jumpHost: b
      privateKeys: ['file://C:\keys\id_sample']
",
    )
    .unwrap();
    let target = &servers[2];
    assert_eq!(
        target.jump,
        Some((None, "inner.example.com".to_string(), 2200))
    );
    assert_eq!(
        target.key_file.as_deref(),
        Some(Path::new("C:\\keys\\id_sample"))
    );
    assert!(target.password_unreadable);
    assert_eq!(
        servers[1].jump,
        Some((Some("one".to_string()), "outer.example.com".to_string(), 22))
    );
}

#[test]
fn mremoteng_domain_note_and_password_switches() {
    let servers = read_text(
        Source::MRemoteNg,
        "confCons.xml",
        r#"<?xml version="1.0" encoding="utf-8"?><mrng:Connections xmlns:mrng="http://mremoteng.org" Name="Connections"><Node Name="Desk" Type="Connection" Descr="second floor" Protocol="RDP" Hostname="192.0.2.7" Port="3389" Username="sam" Domain="CORP" Password="" InheritPassword="false"/><Node Name="Old" Type="Connection" Protocol="Telnet" Hostname="192.0.2.8" Port="23" Password="c2FtcGxl"/></mrng:Connections>"#,
    )
    .unwrap();
    assert_eq!(servers[0].user.as_deref(), Some("CORP\\sam"));
    assert_eq!(servers[0].note.as_deref(), Some("second floor"));
    assert_eq!(
        (servers[0].protocol, servers[0].password_unreadable),
        (Protocol::Rdp, false)
    );
    assert_eq!(
        (servers[1].protocol, servers[1].password_unreadable),
        (Protocol::Telnet, true)
    );
}

#[test]
fn filezilla_passwords_and_broken_entries() {
    let servers = read_text(
        Source::FileZilla,
        "sitemanager.xml",
        r#"<FileZilla3><Servers>
            <Server><Host>one.example.com</Host><Protocol>1</Protocol><User>dev</User><Pass encoding="base64">c2FtcGxlIHBhc3M=</Pass><Name>One</Name><Comments>staging</Comments></Server>
            <Server><Host>two.example.com</Host><Protocol>0</Protocol><Pass>plain-sample</Pass><Name>Two</Name></Server>
            <Server><Host>three.example.com</Host><Protocol>1</Protocol><Pass encoding="crypt" pubkey="x">AAAA</Pass></Server>
            <Server><Host>user@bad host</Host><Protocol>1</Protocol></Server>
        </Servers></FileZilla3>"#,
    )
    .unwrap();
    assert_eq!(servers.len(), 3);
    assert_eq!(password(&servers[0]), Some("sample pass"));
    assert_eq!(
        (servers[0].protocol, servers[0].note.as_deref()),
        (Protocol::Ssh, Some("staging"))
    );
    assert_eq!(password(&servers[1]), Some("plain-sample"));
    assert_eq!(
        (servers[1].protocol, servers[1].user.as_deref()),
        (Protocol::Other, None)
    );
    assert!(password(&servers[2]).is_none() && servers[2].password_unreadable);
    let debug = format!("{servers:?}");
    assert!(!debug.contains("sample pass") && !debug.contains("plain-sample"));
}

#[test]
fn master_password_reaches_mobaxterm() {
    let (_folder, path) = write(
        "MobaXterm.ini",
        "[Misc]\n[Sesspass]\nme@pc=x\n[Bookmarks]\nBox=#109#0%box.example.com%22%[cred]%\n[Credentials]\ncred=ops:0XROpGmLAYVx\n",
    );
    let locked = read(Source::MobaXterm, &path).unwrap();
    assert!(locked[0].password_unreadable && locked[0].password.is_none());
    let open = read_with_master_password(Source::MobaXterm, &path, "12345678").unwrap();
    assert_eq!(
        (open[0].user.as_deref(), password(&open[0])),
        (Some("ops"), Some("HyperSine"))
    );
}

#[test]
fn a_broken_file_does_not_hide_the_others_in_a_folder() {
    let folder = tempfile::tempdir().unwrap();
    fs::write(folder.path().join("a.duck"), "<plist><dict><key>").unwrap();
    fs::write(
        folder.path().join("b.duck"),
        "<plist><dict><key>Protocol</key><string>sftp</string><key>Hostname</key><string>b.example.com</string></dict></plist>",
    )
    .unwrap();
    assert_eq!(read(Source::Cyberduck, folder.path()).unwrap().len(), 1);
}

#[test]
fn damaged_and_unsuitable_input_gives_an_error_and_never_its_content() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("sample.bin");
    let missing = folder.path().join("missing");
    let deep_json = "[".repeat(100_000);
    let deep_xml = "<a>".repeat(100_000);
    for content in [
        "",
        "secret-sample",
        "{\"host\": 1, \"password\": \"secret-sample\"",
        "<a password=\"secret-sample\"><b></a>",
        "- [secret-sample",
        "\"secret-sample",
        &deep_json,
        &deep_xml,
    ] {
        fs::write(&file, content).unwrap();
        for source in Source::ALL {
            let error = read(source, &file).unwrap_err();
            assert!(!error.to_string().contains("secret-sample"));
            assert!(error.to_string().ends_with('.'), "{error}");
        }
    }
    for source in Source::ALL {
        assert!(read(source, &missing).is_err());
        assert!(read(source, folder.path()).is_err() || source.accepts_folder());
    }
    assert_eq!(read(Source::Tabby, folder.path()), Err(Error::NeedsFile));
    assert_eq!(read(Source::FinalShell, &file), Err(Error::NeedsFolder));

    fs::File::create(&file)
        .unwrap()
        .set_len(17 * 1024 * 1024)
        .unwrap();
    assert_eq!(read(Source::Csv, &file), Err(Error::TooLarge));
}

#[test]
fn installed_programs_are_found_where_they_exist() {
    let root = tempfile::tempdir().unwrap();
    let at = |name: &str| root.path().join(name);
    for folder in [
        "roaming/VanDyke/Config/Sessions",
        "roaming/FileZilla",
        "documents/NetSarang Computer/7/Xshell/Sessions",
        "documents/NetSarang Computer/8/Xshell/Sessions",
        "home/.wind/profiles/default.v10/terminal",
    ] {
        fs::create_dir_all(at(folder)).unwrap();
    }
    fs::write(at("roaming/FileZilla/sitemanager.xml"), "").unwrap();
    fs::write(
        at("home/.wind/profiles/default.v10/terminal/user.sessions"),
        "",
    )
    .unwrap();
    let found = installed_in(&Folders {
        roaming: Some(at("roaming")),
        local: Some(at("local")),
        documents: Some(at("documents")),
        home: Some(at("home")),
    });
    assert_eq!(
        found.iter().map(|(source, _)| *source).collect::<Vec<_>>(),
        [
            Source::SecureCrt,
            Source::Xshell,
            Source::Xshell,
            Source::WindTerm,
            Source::FileZilla
        ]
    );
    assert!(found[2].1.ends_with("NetSarang Computer/8/Xshell/Sessions"));
    // Only looks, on whatever computer the test runs.
    assert!(find_installed().iter().all(|(_, path)| path.exists()));
}
