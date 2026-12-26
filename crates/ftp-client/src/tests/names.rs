//! Listings and changes to names.

use super::*;

fn names(entries: &[crate::Entry]) -> Vec<&str> { entries.iter().map(|entry| entry.name.as_str()).collect() }

fn fill(server: &TestServer) {
    server.set("/docs", Item::Folder);
    server.put("/docs/a file with spaces.txt", *b"hello");
    server.set("/docs/inner", Item::Folder);
    server.set("/docs/link", Item::Link("/docs/a file with spaces.txt".into()));
}

#[tokio::test]
async fn a_folder_is_listed_with_mlsd_if_the_server_knows_it() {
    let (server, client) = start(Settings::default()).await;
    fill(&server);
    let entries = client.list("/docs/").await.expect("a listing");
    assert_eq!(names(&entries), ["a file with spaces.txt", "inner", "link"]);
    assert_eq!((entries[0].kind, entries[0].size, entries[0].modified, entries[0].permissions), (Kind::File, Some(5), Some(MODIFIED), Some(0o644)));
    assert_eq!((entries[1].kind, entries[2].kind), (Kind::Directory, Kind::Symlink));
    assert_eq!(server.count("LIST"), 0);
}

#[tokio::test]
async fn a_folder_is_listed_with_list_otherwise() {
    let (server, client) = start(Settings { features: vec!["SIZE"], ..Settings::default() }).await;
    fill(&server);
    let entries = client.list("/docs").await.expect("a listing");
    assert_eq!(names(&entries), ["a file with spaces.txt", "inner", "link"]);
    assert_eq!((entries[0].kind, entries[0].size, entries[1].kind, entries[2].kind), (Kind::File, Some(5), Kind::Directory, Kind::Symlink));
    assert_eq!(entries[2].link_target.as_deref(), Some("/docs/a file with spaces.txt"));
    assert_eq!((server.count("MLSD"), server.count("LIST")), (0, 1));
    assert!(client.list("/docs/inner").await.expect("a listing").is_empty());
}

#[tokio::test]
async fn a_server_that_takes_the_option_of_list_for_a_name_is_asked_without_it() {
    let refuse = rule(|_, line| (line == "LIST -a").then(|| Act::Say("550 -a: No such file or directory".into())));
    let (server, client) = start(Settings { features: vec!["SIZE"], rule: refuse, ..Settings::default() }).await;
    fill(&server);
    for _ in 0..3 { assert_eq!(client.list("/docs").await.expect("a listing").len(), 3); }
    assert_eq!(server.commands().iter().filter(|(_, line)| line == "LIST -a").count(), 1);
}

#[tokio::test]
async fn hidden_files_do_not_disappear_because_one_listing_did_not_get_through() {
    let first = std::sync::atomic::AtomicBool::new(true);
    let no_data = rule(move |_, line| (line == "LIST -a" && first.swap(false, std::sync::atomic::Ordering::SeqCst)).then(|| Act::Say("425 Can't open data connection.".into())));
    let (server, client) = start(Settings { features: vec!["SIZE"], rule: no_data, ..Settings::default() }).await;
    fill(&server);
    let _ = client.list("/docs").await;
    assert_eq!(client.list("/docs").await.expect("a listing").len(), 3);
    assert!(server.commands().iter().all(|(_, line)| line != "LIST"), "{:?}", server.commands());
}

#[tokio::test]
async fn times_in_a_listing_are_corrected_by_the_clock_of_the_server() {
    // The server is in a zone two hours ahead of UTC.
    let listing = chrono::DateTime::from_timestamp(MODIFIED + 7200, 0).expect("a time").format("12-24-26  %I:%M%p              5 report.txt\r\n").to_string();
    let (server, client) = start(Settings { features: vec!["SIZE", "MDTM"], listing: Some(listing), ..Settings::default() }).await;
    server.put("/report.txt", *b"hello");
    for _ in 0..2 {
        let entries = client.list("/").await.expect("a listing");
        assert_eq!((entries[0].name.as_str(), entries[0].modified), ("report.txt", Some(MODIFIED)));
    }
    assert_eq!(server.count("MDTM"), 1);
}

#[tokio::test]
async fn one_file_is_described_with_whatever_the_server_offers() {
    for features in [vec!["MLST size*;"], vec!["SIZE", "MDTM"], vec!["SIZE"], vec![]] {
        let (server, client) = start(Settings { features: features.clone(), ..Settings::default() }).await;
        fill(&server);
        let file = client.stat("/docs/a file with spaces.txt").await.expect("a file");
        assert_eq!((file.name.as_str(), file.kind, file.size), ("a file with spaces.txt", Kind::File, Some(5)), "{features:?}");
        let folder = client.stat("/docs/inner").await.expect("a folder");
        assert_eq!((folder.name.as_str(), folder.kind), ("inner", Kind::Directory), "{features:?}");
        assert_eq!(client.stat("/").await.expect("a folder").kind, Kind::Directory);
        let error = client.stat("/docs/nothing").await.expect_err("no file");
        assert!(matches!(error, FtpError::NotFound(_)) && error.to_string().contains("no such file"), "{features:?}: {error}");
    }
}

#[tokio::test]
async fn whether_a_name_is_free_is_told_without_a_list_of_the_folder() {
    // vsftpd gives no reasons.
    let (server, client) = start(Settings { features: vec!["SIZE", "MDTM"], gone: "550 Could not get file size.", ..Settings::default() }).await;
    fill(&server);
    assert!(client.find("/docs/nothing").await.expect("an answer").is_none());
    let file = client.find("/docs/a file with spaces.txt").await.expect("an answer").expect("a file");
    assert_eq!((file.kind, file.size, file.modified, file.permissions), (Kind::File, Some(5), Some(MODIFIED), None));
    assert_eq!(client.find("/docs/inner").await.expect("an answer").map(|entry| entry.kind), Some(Kind::Directory));
    assert_eq!(server.count("LIST"), 0);
    // Whoever has to tell a folder nobody may enter from one that is missing needs the list.
    assert!(matches!(client.stat("/docs/nothing").await, Err(FtpError::NotFound(_))));
    assert_eq!(server.count("LIST"), 1);

    // A server without SIZE says only in the list that there is a file.
    let (server, client) = start(Settings { features: vec![], ..Settings::default() }).await;
    fill(&server);
    assert_eq!(client.find("/docs/a file with spaces.txt").await.expect("an answer").and_then(|entry| entry.size), Some(5));
    assert!(client.find("/docs/nothing").await.expect("an answer").is_none());
}

#[tokio::test]
async fn files_of_one_folder_share_the_list_that_tells_their_rights() {
    let (server, client) = start(Settings { features: vec!["SIZE", "MDTM"], ..Settings::default() }).await;
    fill(&server);
    server.set("/docs/secret", Item::File { bytes: Arc::default(), modified: MODIFIED, mode: 0o600 });
    let names = ["/docs/link", "/docs/secret", "/docs/nothing"];
    let found = futures_util::future::join_all(names.map(|name| client.find_in_list(name))).await;
    let found: Vec<_> = found.into_iter().map(|entry| entry.expect("an answer").map(|entry| (entry.kind, entry.permissions))).collect();
    assert_eq!((found[0].map(|(kind, _)| kind), found[1], found[2]), (Some(Kind::Symlink), Some((Kind::File, Some(0o600))), None));
    assert_eq!(server.count("LIST"), 1);
    assert!(client.find_in_list("/docs/inner/x").await.expect("an answer").is_none());
    assert_eq!(server.count("LIST"), 2);
}

#[tokio::test]
async fn names_with_line_breaks_are_refused_before_anything_is_sent() {
    let (server, client) = start(Settings::default()).await;
    server.put("/x", *b"x");
    server.forget_commands();
    for name in ["/x\r\nDELE /x", "/x\nDELE /x", "/x\rDELE /x", "/x\0"] {
        assert!(matches!(client.list(name).await, Err(FtpError::Unsupported(_))));
        assert!(matches!(client.stat(name).await, Err(FtpError::Unsupported(_))));
        assert!(matches!(client.make_dir(name).await, Err(FtpError::Unsupported(_))));
        assert!(matches!(client.remove_file(name).await, Err(FtpError::Unsupported(_))));
        assert!(matches!(client.rename("/x", name).await, Err(FtpError::Unsupported(_))));
        let disk = Disk::new();
        assert!(matches!(client.download(name, Some(1), 0, disk.create("y"), &none).await, Err(FtpError::Unsupported(_))));
        assert!(matches!(client.upload(disk.with("z", b"z"), 0, 1, name, &none).await, Err(FtpError::Unsupported(_))));
    }
    client.list("/").await.expect("the connection still works");
    assert!(server.bytes("/x").is_some());
    let dangerous = |line: &str| ["DELE", "RNFR", "MKD", "RETR", "STOR"].iter().any(|name| line.starts_with(name));
    assert!(!server.commands().iter().any(|(_, line)| dangerous(line)), "{:?}", server.commands());
}

#[tokio::test]
async fn folders_and_files_are_made_renamed_and_removed() {
    let (server, client) = start(Settings::default()).await;
    client.make_dir("/new").await.expect("a folder");
    client.make_dir("/new").await.expect("no error, it is a folder");
    server.put("/file", *b"1");
    let error = client.make_dir("/file").await.expect_err("a file is in the way");
    assert!(error.to_string().contains("It is there already"), "{error}");
    client.rename("/file", "/new/file").await.expect("another name");
    assert!(server.item("/file").is_none() && server.item("/new/file").is_some());
    assert!(matches!(client.rename("/file", "/new/other").await, Err(FtpError::NotFound(_))));
    assert!(client.remove_dir("/new").await.is_err(), "it is not empty");
    client.remove_file("/new/file").await.expect("gone");
    assert!(matches!(client.remove_file("/new/file").await, Err(FtpError::NotFound(_))));
    client.remove_dir("/new").await.expect("gone");
    assert!(server.item("/new").is_none());
}

#[tokio::test]
async fn times_and_rights_are_set_if_the_server_can_do_it() {
    let (server, client) = start(Settings::default()).await;
    server.put("/x", *b"x");
    assert!(client.set_modified("/x", 1_000_000_000).await.expect("an answer"));
    assert!(client.set_permissions("/x", 0o750).await.expect("an answer"));
    assert!(matches!(server.item("/x"), Some(Item::File { modified: 1_000_000_000, mode: 0o750, .. })));

    let ignorant = rule(|_, line| line.starts_with("SITE").then(|| Act::Say("500 Unknown command".into())));
    let (server, client) = start(Settings { features: vec!["SIZE", "MDTM"], rule: ignorant, ..Settings::default() }).await;
    server.put("/x", *b"x");
    for _ in 0..2 {
        assert!(!client.set_modified("/x", 1_000_000_000).await.expect("an answer"));
        assert!(!client.set_permissions("/x", 0o750).await.expect("an answer"));
    }
    assert_eq!((server.count("MDTM"), server.count("SITE")), (1, 1), "the second time nobody asks");
}

#[tokio::test]
async fn answers_in_pieces_and_servers_that_lose_commands_make_no_difference() {
    for (pieces, single, greeting) in [(true, false, "220-Hello\r\n220 there"), (false, true, "220 Microsoft FTP Service")] {
        let (server, client) = start(Settings { pieces, single, greeting, ..Settings::default() }).await;
        fill(&server);
        assert_eq!(client.list("/docs").await.expect("a listing").len(), 3);
        assert_eq!(client.stat("/docs/inner").await.expect("a folder").kind, Kind::Directory);
        client.rename("/docs/inner", "/docs/other").await.expect("another name");
        let (disk, bytes) = (Disk::new(), pattern(100_000));
        client.upload(disk.with("here", &bytes), 0, 100_000, "/docs/up", &none).await.expect("an upload");
        client.download("/docs/up", Some(100_000), 0, disk.create("down"), &none).await.expect("a download");
        assert!(disk.read("down") == bytes);
    }
}
