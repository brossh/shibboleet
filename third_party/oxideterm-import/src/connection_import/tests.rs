// Derived from OxideTerm, revision d498aa6e46 (crates/connection/oxideterm-connections/src/connection_import.rs, its test module).
// Copyright (c) 2026 OxideTerm contributors.
// SPDX-License-Identifier: GPL-3.0-only
// Modified for BroSSH, 2026-12-23. See README.md for the changes.

use std::{
    io::Write,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use super::*;

fn drafts(source: ConnectionImportSource, path: &Path) -> Vec<ImportedConnectionDraft> {
    parse_import_path(source, path, None).unwrap_or_else(|error| panic!("{path:?}: {error}"))
}

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("connection_import")
        .join(name)
}

fn temp_import_file(extension: &str, content: &str) -> PathBuf {
    let id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("oxideterm-import-{id}.{extension}"));
    std::fs::write(&path, content).unwrap();
    path
}

#[test]
fn import_previews_preserve_source_metadata_and_exclude_embedded_secrets() {
    use ImportedConnectionAuthType::{Key, Password};
    let legacy = temp_import_file(
        "json",
        r#"[{"id":"legacy","title":"Legacy","host":"legacy.example.com","username":"root","port":"2225","type":"ssh"}]"#,
    );
    let finalshell_rows = vec![(
        "FinalShell Gateway",
        "finalshell.example.com",
        2224,
        "admin",
        Some("Imported/Production"),
        Password,
    )];
    for (source, path, expected, warning_count, unsupported, secrets) in [
        (
            ConnectionImportSource::SecureCrt,
            fixture_path("securecrt/basic.ini"),
            vec![(
                "basic",
                "gpu.example.com",
                2222,
                "alice",
                Some("Imported"),
                Key,
            )],
            1,
            vec!["Password V2"],
            vec!["redacted-encrypted-value"],
        ),
        (
            ConnectionImportSource::SecureCrt,
            fixture_path("securecrt/export.xml"),
            vec![(
                "Gateway",
                "gateway.example.com",
                2202,
                "deploy",
                Some("Imported/Production"),
                Key,
            )],
            1,
            vec!["Password V2"],
            vec!["securecrt-secret-sentinel"],
        ),
        (
            ConnectionImportSource::Termius,
            fixture_path("termius/export.json"),
            vec![
                (
                    "Inference A",
                    "gpu-a.example.com",
                    22,
                    "root",
                    Some("Imported"),
                    Key,
                ),
                (
                    "Inference B",
                    "gpu-b.example.com",
                    2200,
                    "ubuntu",
                    Some("Imported"),
                    Password,
                ),
            ],
            1,
            vec!["encryptedPassword"],
            vec!["redacted-encrypted-value"],
        ),
        (
            ConnectionImportSource::MobaXterm,
            fixture_path("mobaxterm/bookmarks.mxtsessions"),
            vec![(
                "Prod GPU",
                "prod-gpu.example.com",
                2200,
                "deploy",
                Some("Imported/Production/GPU"),
                Password,
            )],
            1,
            vec!["ImgNum"],
            vec![],
        ),
        (
            ConnectionImportSource::WindTerm,
            fixture_path("windterm/user.sessions"),
            vec![
                (
                    "Wind Prod",
                    "wind.example.com",
                    2222,
                    "admin",
                    Some("Imported/Production/Edge"),
                    Password,
                ),
                (
                    "Lab Telnet",
                    "ignored.example.com",
                    23,
                    "",
                    Some("Imported"),
                    Password,
                ),
            ],
            0,
            vec![],
            vec![],
        ),
        (
            ConnectionImportSource::Electerm,
            fixture_path("electerm/bookmarks.json"),
            vec![
                (
                    "Electerm Gateway",
                    "electerm.example.com",
                    2223,
                    "ops",
                    Some("Imported/Production/Edge"),
                    Password,
                ),
                (
                    "Lab Telnet",
                    "telnet.example.com",
                    23,
                    "",
                    Some("Imported"),
                    Password,
                ),
            ],
            4,
            vec![
                "passphrase",
                "privateKey",
                "connectionHoppings",
                "sshTunnels",
            ],
            vec![
                "electerm-private-key-sentinel",
                "electerm-passphrase-sentinel",
                "nested-secret-sentinel",
            ],
        ),
        (
            ConnectionImportSource::Electerm,
            legacy.clone(),
            vec![(
                "Legacy",
                "legacy.example.com",
                2225,
                "root",
                Some("Imported"),
                Password,
            )],
            0,
            vec![],
            vec![],
        ),
        (
            ConnectionImportSource::FinalShell,
            fixture_path("finalshell"),
            finalshell_rows.clone(),
            4,
            vec![
                "password",
                "secret_key_id",
                "proxy_id",
                "port_forwarding_list",
            ],
            vec!["finalshell-password-sentinel"],
        ),
        (
            ConnectionImportSource::FinalShell,
            fixture_path("finalshell/conn"),
            finalshell_rows,
            4,
            vec![
                "password",
                "secret_key_id",
                "proxy_id",
                "port_forwarding_list",
            ],
            vec!["finalshell-password-sentinel"],
        ),
    ] {
        let drafts = drafts(source, &path);
        assert_eq!(drafts.len(), expected.len(), "{path:?}");
        assert_eq!(
            drafts
                .iter()
                .map(|draft| (
                    draft.name.as_str(),
                    draft.host.as_str(),
                    draft.port,
                    draft.username.as_str(),
                    draft.group.as_deref(),
                    draft.auth_type,
                ))
                .collect::<Vec<_>>(),
            expected,
            "{path:?}"
        );
        assert_eq!(
            drafts
                .iter()
                .map(|draft| draft.warnings.len())
                .sum::<usize>(),
            warning_count,
            "{path:?}"
        );
        assert_eq!(
            drafts
                .iter()
                .flat_map(|draft| draft.unsupported_fields.iter().map(String::as_str))
                .collect::<Vec<_>>(),
            unsupported,
            "{path:?}"
        );
        if source == ConnectionImportSource::SecureCrt {
            assert!(
                drafts[0]
                    .warnings
                    .iter()
                    .any(|warning| warning == "Password was not imported")
            );
        }
        let debug = format!("{drafts:?}");
        for secret in secrets {
            assert!(!debug.contains(secret), "{path:?}: debug secret");
        }
    }
    fs::remove_file(legacy).unwrap();
}

#[test]
fn previews_xshell_archive_sessions_with_entry_groups() {
    let path = temp_import_file("xts", "");
    {
        let file = std::fs::File::create(&path).unwrap();
        let mut archive = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        archive
            .start_file("Xshell/Sessions/Production/GPU/model.xsh", options)
            .unwrap();
        archive
            .write_all(
                b"[CONNECTION]\nProtocol=SSH\nHost=archive.example.com\nPort=2201\n\n[AUTHENTICATION]\nUserName=ops\n",
            )
            .unwrap();
        archive.finish().unwrap();
    }

    let drafts = drafts(ConnectionImportSource::Xshell, &path);

    let draft = &drafts[0];
    assert_eq!(drafts.len(), 1);
    assert_eq!(draft.name, "model");
    assert_eq!(draft.host, "archive.example.com");
    assert_eq!(draft.username, "ops");
    assert_eq!(draft.group.as_deref(), Some("Imported/Production/GPU"));
    assert!(draft.source_path.contains("Production/GPU/model.xsh"));
    let _ = std::fs::remove_file(path);
}

#[test]
fn xshell_session_keeps_metadata() {
    let path = fixture_path("xshell/model.xsh");
    let drafts = drafts(ConnectionImportSource::Xshell, &path);
    let draft = &drafts[0];
    assert_eq!(draft.name, "model");
    assert_eq!(draft.host, "10.0.0.8");
    assert_eq!(draft.username, "ubuntu");
    assert!(
        draft
            .warnings
            .iter()
            .any(|warning| warning == "Password was not imported")
    );
    assert!(draft.password_unreadable);
}

#[test]
fn invalid_import_files_report_errors_without_producing_drafts() {
    for (source, extension, content, message) in [
        (
            ConnectionImportSource::Xshell,
            "xsh",
            "UserName=alice\n",
            "Missing host.",
        ),
        (
            ConnectionImportSource::Termius,
            "json",
            "{",
            "Invalid JSON.",
        ),
    ] {
        let path = temp_import_file(extension, content);
        let result = parse_import_path(source, &path, None);
        fs::remove_file(&path).unwrap();
        assert_eq!(result, Err(ConnectionImportError::Invalid(message)));
    }
}

#[test]
fn xshell_preview_reports_unsupported_fields_and_invalid_ports() {
    for (content, warning, unsupported) in [
        (
            "Host=gpu.invalid\nUserName=alice\nPort=abc\n",
            "Invalid port; defaulted to 22",
            vec![],
        ),
        (
            "Host=gpu.invalid\nUserName=alice\nProxyServer=jump.example.com\n",
            "Proxy/jump setting was not imported",
            vec!["ProxyServer"],
        ),
    ] {
        let path = temp_import_file("xsh", content);
        let drafts = drafts(ConnectionImportSource::Xshell, &path);
        fs::remove_file(path).unwrap();
        let [draft] = drafts.as_slice() else {
            panic!("expected one draft");
        };
        assert_eq!(
            (draft.host.as_str(), draft.username.as_str(), draft.port),
            ("gpu.invalid", "alice", 22)
        );
        assert!(draft.proxy_chain.is_empty());
        assert_eq!(draft.warnings, [warning]);
        assert_eq!(draft.unsupported_fields, unsupported);
    }
}

#[test]
fn exported_bookmarks_preserve_hierarchy_and_omit_credentials() {
    use ConnectionImportSource::*;
    use ImportedConnectionProtocol::*;
    let root = tempfile::tempdir().unwrap();
    let cases = [
        (
            RoyalTs,
            "sites.json",
            r#"{"Objects":[{"Type":"RoyalFolder","Name":"Ops","Items":[{"Type":"RoyalVNCConnection","Name":"Screen","ComputerName":"mac","Password":"omit-me"},{"Type":"RoyalRDSConnection","ComputerName":"win"},{"Type":"RoyalSSHConnection","ComputerName":"shell"},{"Type":"RoyalFileTransferConnection","Protocol":"FTP","ComputerName":"files"}]}]}"#,
            vec![
                ("Screen", Vnc, 5900, "Imported/Ops"),
                ("win", Rdp, 3389, "Imported/Ops"),
                ("shell", Ssh, 22, "Imported/Ops"),
                ("files", Ftp, 21, "Imported/Ops"),
            ],
        ),
        (
            MRemoteNg,
            "confCons.xml",
            r#"<Connections><Node Type="Container" Name="Lab"><Node Type="Container" Name="EU"><Node Type="Connection" Name="Desk" Protocol="RDP" Hostname="pc" Username="sam" Domain="CORP" Port="3390" Password="omit-me"/><Node Type="Connection" Protocol="SSH2" Hostname="bastion"/></Node></Node></Connections>"#,
            vec![
                ("Desk", Rdp, 3390, "Imported/Lab/EU"),
                ("bastion", Ssh, 22, "Imported/Lab/EU"),
            ],
        ),
        (
            SuperPutty,
            "Sessions.XML",
            r#"<ArrayOfSessionData><SessionData SessionId="EU/Lab/Jump" Host="jump" Port="2200" Proto="SSH" Username="admin" ExtraArgs="-pw omit-me"/></ArrayOfSessionData>"#,
            vec![("Jump", Ssh, 2200, "Imported/EU/Lab")],
        ),
        (
            SuperPutty,
            "mtputty.xml",
            r#"<Servers><Node Type="0"><DisplayName>US</DisplayName><Node Type="1"><DisplayName>DB</DisplayName><ServerName>db</ServerName><Password>omit-me</Password></Node></Node></Servers>"#,
            vec![("DB", Ssh, 22, "Imported/US")],
        ),
        (
            FileZilla,
            "sitemanager.xml",
            r#"<FileZilla3><Servers><Folder>Ops &amp; IT<Folder>West<Server><Host>box</Host><Protocol>1</Protocol><User>dev</User><Keyfile>/id</Keyfile><RemoteDir>1 0 3 srv 5 my 数据</RemoteDir><Pass encoding="base64">omit-me</Pass><Name>Data</Name></Server><Server><Host>pub</Host><Protocol>0</Protocol><RemoteDir>/public</RemoteDir></Server><Server><Host>safe</Host><Protocol>4</Protocol></Server></Folder></Folder></Servers></FileZilla3>"#,
            vec![
                ("Data", Sftp, 22, "Imported/Ops & IT/West"),
                ("pub", Ftp, 21, "Imported/Ops & IT/West"),
                ("safe", Ftps, 21, "Imported/Ops & IT/West"),
            ],
        ),
        (
            Cyberduck,
            "site.duck",
            r#"<?xml version="1.0"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd"><plist version="1.0"><dict><key>Nickname</key><string>Lake</string><key>Protocol</key><string>sftp</string><key>Hostname</key><string>lake</string><key>Port</key><integer>2222</integer><key>Path</key><string>/lake</string><key>Password</key><data>omit-me</data></dict></plist>"#,
            vec![("Lake", Sftp, 2222, "")],
        ),
        (
            Zoc,
            "hosts.ini",
            "[Old]\nHost=old\nDevice=Telnet\n[Build]\nConnect=build:2022\nConnectionType=SSH\nUser=ci\nFolder=Lab/CI\nKeyFile=/key\nEncryptedPassword=omit-me",
            vec![("Build", Ssh, 2022, "Imported/Lab/CI")],
        ),
    ];
    for (source, file, text, expected) in cases {
        let dir = root.path().join(file.to_owned() + ".d");
        fs::create_dir(&dir).unwrap();
        let path = dir.join(file);
        fs::write(&path, text).unwrap();
        let input = if matches!(source, Cyberduck | SuperPutty) {
            dir
        } else {
            path
        };
        let drafts = drafts(source, &input);
        assert!(!format!("{drafts:?}").contains("omit-me"));
        assert_eq!(
            drafts
                .iter()
                .map(|d| (
                    d.name.as_str(),
                    d.protocol,
                    d.port,
                    d.group.as_deref().unwrap_or("")
                ))
                .collect::<Vec<_>>(),
            expected,
            "{file}"
        );
        let first = &drafts[0];
        assert_eq!(first.warnings, ["Password was not imported"], "{file}");
        assert!(
            first.password.is_none() && first.password_unreadable,
            "{file}"
        );
        match source {
            MRemoteNg => assert_eq!(first.domain.as_deref(), Some("CORP")),
            FileZilla => {
                assert_eq!(first.initial_remote_path.as_deref(), Some("/srv/my 数据"));
                assert_eq!(drafts[1].initial_remote_path.as_deref(), Some("/public"));
                assert_eq!(first.key_path.as_deref(), Some("/id"));
            }
            Cyberduck => assert_eq!(first.initial_remote_path.as_deref(), Some("/lake")),
            Zoc => assert_eq!(first.key_path.as_deref(), Some("/key")),
            _ => {}
        }
    }
}

#[test]
fn csv_columns_become_servers() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("records.csv");
    fs::write(&file,concat!(
        "\u{feff}Title,Folder,TYPE,Address,Port,User,Auth_Type,Private_Key,Remote_Path,Tags,Password\r\n",
        "\"Ops, \"\"A\"\"\",Lab,ssh,jump,,sam,agent,,,\"one,two\",\"omit-me\r\nsecond\"\r\n",
        "Files,Lab/EU,sftp,box,2222,dev,key,/id,/srv,,\n",
        "Public,Web,ftp,pub,,guest,,,/pub,,\n",
        "TLS,Web,ftps,secure,990,alice,,,/drop,,\n",
        "Explicit,,ftps,other,,bob,,,,,\n",
        "Desktop,,rdp,win,,sam,,,,,\n",
        "View,,vnc,mac,,sam,,,,,\n",
    )).unwrap();
    let drafts = drafts(ConnectionImportSource::Csv, &file);
    assert!(!format!("{drafts:?}").contains("omit-me"));
    assert_eq!(drafts.len(), 7);
    assert_eq!(drafts[0].name, "Ops, \"A\"");
    assert_eq!(drafts[0].auth_type, ImportedConnectionAuthType::Agent);
    assert_eq!(
        drafts[0].password.as_ref().map(SecretString::expose_secret),
        Some("omit-me\r\nsecond")
    );
    assert!(drafts[0].warnings.is_empty() && !drafts[0].password_unreadable);
    let sftp = &drafts[1];
    assert_eq!(
        (sftp.name.as_str(), sftp.username.as_str(), sftp.port),
        ("Files", "dev", 2222)
    );
    assert_eq!(sftp.group.as_deref(), Some("Imported/Lab/EU"));
    assert_eq!(sftp.initial_remote_path.as_deref(), Some("/srv"));
    assert_eq!(sftp.key_path.as_deref(), Some("/id"));
    for (name, protocol, port, user, path) in [
        (
            "Public",
            ImportedConnectionProtocol::Ftp,
            21,
            "guest",
            Some("/pub"),
        ),
        (
            "TLS",
            ImportedConnectionProtocol::Ftps,
            990,
            "alice",
            Some("/drop"),
        ),
        (
            "Explicit",
            ImportedConnectionProtocol::Ftps,
            21,
            "bob",
            None,
        ),
        (
            "Desktop",
            ImportedConnectionProtocol::Rdp,
            3389,
            "sam",
            None,
        ),
        ("View", ImportedConnectionProtocol::Vnc, 5900, "sam", None),
    ] {
        let draft = drafts.iter().find(|draft| draft.name == name).unwrap();
        assert_eq!(
            (
                draft.protocol,
                draft.port,
                draft.username.as_str(),
                draft.initial_remote_path.as_deref()
            ),
            (protocol, port, user, path)
        );
    }
}

#[test]
fn imports_tabby_rdm_and_xshell_rdp_directory() {
    let root = tempfile::tempdir().unwrap();

    // 1. Tabby YAML: resolves group id, jumpHost chain, filters non-SSH, keeps a plain password.
    let tabby_path = root.path().join("tabby.yaml");
    fs::write(
        &tabby_path,
        r#"
groups:
  - id: grp-prod
    name: Production/EU
profiles:
  - id: p-local
    type: local
    name: Local Shell
  - id: p-bastion
    type: ssh
    name: Bastion
    group: grp-prod
    options:
      host: bastion.example.com
      port: 2200
      user: jump
      auth: publicKey
      privateKeys:
        - /keys/bastion
      agentForward: true
  - id: p-app
    type: ssh
    name: App Server
    group: grp-prod
    options:
      host: 10.0.1.5
      user: deploy
      password: tabby-plaintext-secret
      jumpHost: p-bastion
"#,
    )
    .unwrap();
    let tabby_drafts = drafts(ConnectionImportSource::Tabby, &tabby_path);
    assert_eq!(tabby_drafts.len(), 2);
    let app = tabby_drafts
        .iter()
        .find(|d| d.name == "App Server")
        .unwrap();
    assert_eq!(app.group.as_deref(), Some("Imported/Production/EU"));
    assert_eq!(app.proxy_chain.len(), 1);
    assert_eq!(app.proxy_chain[0].host, "bastion.example.com");
    assert_eq!(app.proxy_chain[0].port, 2200);
    assert_eq!(
        app.password.as_ref().map(SecretString::expose_secret),
        Some("tabby-plaintext-secret")
    );
    assert!(
        !format!("{tabby_drafts:?}").contains("tabby-plaintext-secret"),
        "debug output must never expose the password"
    );

    // 2. Remote Desktop Manager JSON: imports SSH + RDP (with domain) + VNC, keeps the plain password out of debug output.
    let rdm_path = root.path().join("rdm.json");
    fs::write(
        &rdm_path,
        r#"{
  "Connections": [
{
  "ConnectionType": "Group",
  "Name": "Corp",
  "Connections": [
    {
      "ConnectionType": "SSHShell",
      "Name": "Linux Box",
      "Host": "linux.corp.local",
      "Port": 22,
      "Credentials": { "UserName": "ops", "SafePassword": "enc" }
    },
    {
      "ConnectionType": "RDPConfigured",
      "Name": "Win Jump",
      "Host": "win.corp.local:3390",
      "Credentials": { "UserName": "CORP\\alice", "Password": "rdm-secret-value" }
    },
    {
      "ConnectionType": "VNC",
      "Name": "Mac Build",
      "Host": "mac.corp.local"
    }
  ]
}
  ]
}"#,
    )
    .unwrap();
    let rdm_drafts = drafts(ConnectionImportSource::RemoteDesktopManager, &rdm_path);
    assert_eq!(rdm_drafts.len(), 3);
    assert!(
        !format!("{rdm_drafts:?}").contains("rdm-secret-value"),
        "debug output must not leak the plaintext password"
    );
    let rdm_rdp = rdm_drafts.iter().find(|d| d.name == "Win Jump").unwrap();
    assert_eq!(rdm_rdp.protocol, ImportedConnectionProtocol::Rdp);
    assert_eq!(rdm_rdp.port, 3390);
    assert_eq!(rdm_rdp.username, "alice");
    assert_eq!(rdm_rdp.domain.as_deref(), Some("CORP"));
    assert_eq!(rdm_rdp.group.as_deref(), Some("Imported/Corp"));
    assert_eq!(
        rdm_rdp.password.as_ref().map(SecretString::expose_secret),
        Some("rdm-secret-value")
    );
    let linux = rdm_drafts.iter().find(|d| d.name == "Linux Box").unwrap();
    assert!(linux.password.is_none() && linux.password_unreadable);

    // 3. Xshell whole-directory with nested Sessions/ tree + SSH + RDP (.xsh & .xrdp).
    let xshell_root = root.path().join("Xshell");
    let win_dir = xshell_root.join("Sessions").join("Prod").join("Windows");
    fs::create_dir_all(&win_dir).unwrap();
    fs::write(
        xshell_root.join("Sessions").join("Prod").join("web.xsh"),
        "[CONNECTION]\nProtocol=SSH\nHost=web.prod.local\nPort=22\n[CONNECTION:AUTHENTICATION]\nUserName=ubuntu\n",
    )
    .unwrap();
    fs::write(
        win_dir.join("ad01.xsh"),
        "[CONNECTION]\nProtocol=RDP\nHost=ad01.prod.local\nPort=3389\n[CONNECTION:AUTHENTICATION]\nUserName=AD\\admin\n",
    )
    .unwrap();
    fs::write(
        win_dir.join("sql01.xrdp"),
        "[CONNECTION]\nHost=sql01.prod.local\nPort=3399\nUserName=sa\n",
    )
    .unwrap();
    fs::write(win_dir.join("readme.txt"), "not a session").unwrap();

    let xshell_drafts = drafts(ConnectionImportSource::Xshell, &xshell_root);
    assert_eq!(xshell_drafts.len(), 3);
    let ad01 = xshell_drafts.iter().find(|d| d.name == "ad01").unwrap();
    assert_eq!(ad01.protocol, ImportedConnectionProtocol::Rdp);
    assert_eq!(ad01.group.as_deref(), Some("Imported/Prod/Windows"));
    assert_eq!(ad01.domain.as_deref(), Some("AD"));
    assert_eq!(ad01.username, "admin");
}
