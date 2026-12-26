//! Downloads and uploads, and everything that can happen to them.

use super::*;
use crate::testing::Line;

const LARGE: usize = 24 * MIB;

/// So slow that several connections pay off.
fn far() -> Line { Line { round_trip: millis(10), window: 128 * 1024, rate: 0 } }

fn is(command: &str) -> impl Fn(&str) -> bool + '_ { move |line| line.split(' ').next() == Some(command) }

/// Something that happens only once, whoever asks for it.
fn once(which: impl Fn(usize, &str) -> bool + Send + Sync + 'static, act: Act) -> Option<Rule> {
    let done = std::sync::atomic::AtomicBool::new(false);
    rule(move |number, line| (which(number, line) && !done.swap(true, std::sync::atomic::Ordering::SeqCst)).then(|| act.clone()))
}

/// Downloads `/large` completely and checks it.
async fn fetch_large(server: &TestServer, client: &FtpClient, bytes: &[u8]) {
    server.put("/large", bytes);
    let disk = Disk::new();
    let (reports, path) = (Reports::default(), disk.path("large"));
    let progress = |value| {
        assert!(std::fs::metadata(&path).expect("a file").len() >= value, "what is reported must be there");
        reports.note(value);
    };
    let end = client.download("/large", Some(bytes.len() as u64), 0, disk.create("large"), &progress).await.expect("a download");
    assert_eq!(end, bytes.len() as u64);
    assert!(disk.read("large") == bytes, "the file is not the same");
    let reports = reports.all();
    assert!(reports.windows(2).all(|pair| pair[0] <= pair[1]) && reports.last() == Some(&end), "{reports:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_large_file_comes_over_several_connections_if_that_is_faster() {
    let (server, client) = start(Settings { line: far(), ..Settings::default() }).await;
    let mut options = server.options();
    options.connections = 1;
    let alone = FtpClient::connect_with(options, quick()).await.expect("a login");
    let bytes = pattern(2 * LARGE);
    let begun = Instant::now();
    fetch_large(&server, &alone, &bytes).await;
    let (time, begun) = (begun.elapsed(), Instant::now());
    drop(alone);
    fetch_large(&server, &client, &bytes).await;
    println!("{time:?} with one connection, {:?} with up to {}", begun.elapsed(), server.most_logins());
    assert!(server.most_logins() >= 4, "{}", server.most_logins());
    assert!(begun.elapsed() < time * 3 / 4, "{:?} instead of {time:?}", begun.elapsed());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn more_connections_are_given_up_when_they_bring_nothing() {
    let (server, client) = start(Settings { line: Line { round_trip: millis(4), window: 0, rate: 20_000_000 }, ..Settings::default() }).await;
    fetch_large(&server, &client, &pattern(2 * LARGE)).await;
    assert!(server.most_logins() <= 2, "{}", server.most_logins());
    assert!(server.count("RETR") <= 3, "{:?}", server.count("RETR"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_part_that_fails_or_stalls_is_taken_over_by_another_connection() {
    for act in [Act::Cut(300_000), Act::Stall(300_000), Act::Say("426 Not now".into()), Act::HangUp] {
        for number in [0, 1] {
            let fail = once(move |login, line| login == number && is("RETR")(line), act.clone());
            let (server, client) = start(Settings { line: far(), rule: fail, ..Settings::default() }).await;
            fetch_large(&server, &client, &pattern(LARGE + 12_345)).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_connection_does_not_hold_up_the_others() {
    // The one that brings the beginning of the file becomes very slow.
    let slow = once(|login, line| login == 0 && is("RETR")(line), Act::Slow(300_000));
    let (server, client) = start(Settings { line: far(), rule: slow, ..Settings::default() }).await;
    let begun = Instant::now();
    fetch_large(&server, &client, &pattern(LARGE)).await;
    assert!(begun.elapsed() < Duration::from_secs(15), "alone it takes 80 s: {:?}", begun.elapsed());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_that_begins_at_the_wrong_place_does_not_spoil_the_file() {
    let lie = rule(|_, line| line.starts_with("REST").then(|| Act::Say("350 Of course".into())));
    let (server, client) = start(Settings { line: far(), rule: lie, ..Settings::default() }).await;
    fetch_large(&server, &client, &pattern(LARGE)).await;
    assert!(server.count("REST") > 0, "it was tried");
    // Also when it has to go on after a break.
    let cut = once(|_, line| is("RETR")(line), Act::Cut(500_000)).expect("a rule");
    let both = rule(move |number, line| if is("REST")(line) { Some(Act::Say("350 Of course".into())) } else { cut(number, line) });
    let (server, client) = start(Settings { rule: both, ..Settings::default() }).await;
    let (disk, bytes) = (Disk::new(), pattern(900_000));
    server.put("/x", bytes.clone());
    client.download("/x", Some(900_000), 0, disk.create("x"), &none).await.expect("a download");
    assert!(disk.read("x") == bytes);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_rest_a_large_file_comes_over_one_connection() {
    let features = vec!["SIZE", "MDTM"];
    let (server, client) = start(Settings { line: far(), features, ..Settings::default() }).await;
    fetch_large(&server, &client, &pattern(LARGE)).await;
    assert!(server.count("RETR") <= 2, "{}", server.count("RETR"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_that_changes_during_the_download_is_an_error() {
    let (server, client) = start(Settings { line: far(), ..Settings::default() }).await;
    server.put("/large", pattern(LARGE));
    let disk = Disk::new();
    let change = async {
        until("several connections are at work", || server.count("RETR") >= 2).await;
        server.set("/large", Item::File { bytes: Arc::new(pattern(LARGE)), modified: MODIFIED + 60, mode: 0o644 });
    };
    let (result, ()) = tokio::join!(client.download("/large", Some(LARGE as u64), 0, disk.create("large"), &none), change);
    let error = result.expect_err("it is another file now");
    assert!(error.to_string().contains("was changed"), "{error}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_log_that_grows_is_copied_over_several_connections() {
    let (server, client) = start(Settings { line: far(), ..Settings::default() }).await;
    let all = pattern(LARGE + 3 * MIB);
    // It has grown since the folder was listed, and goes on doing so.
    server.put("/log", &all[..LARGE + MIB]);
    let disk = Disk::new();
    let grow = async {
        until("several connections are at work", || server.count("RETR") >= 2).await;
        server.set("/log", Item::File { bytes: Arc::new(all.clone()), modified: MODIFIED + 60, mode: 0o644 });
    };
    let (end, ()) = tokio::join!(client.download("/log", Some(LARGE as u64), 0, disk.create("log"), &none), grow);
    let end = end.expect("a download") as usize;
    assert!(end >= LARGE + MIB, "{end}");
    assert!(disk.read("log") == all[..end]);
    assert!(server.most_logins() >= 3, "{}", server.most_logins());
}

#[tokio::test]
async fn a_file_that_ends_too_early_is_never_taken_for_the_whole() {
    for security in [Security::None, Security::Explicit] {
        // The server says it has sent everything, but something has been lost on the way.
        let (server, client) = start(Settings { security, rule: once(|_, line| is("RETR")(line), Act::Short(300_000)), ..Settings::default() }).await;
        let (disk, bytes) = (Disk::new(), pattern(900_000));
        server.put("/x", bytes.clone());
        client.download("/x", Some(900_000), 0, disk.create("x"), &none).await.expect("a download");
        assert!(disk.read("x") == bytes);
        assert_eq!(server.count("RETR"), 2);
        let (server, client) = start(Settings { security, rule: rule(|_, line| is("RETR")(line).then_some(Act::Short(0))), ..Settings::default() }).await;
        server.put("/x", bytes.clone());
        let error = client.download("/x", Some(900_000), 0, disk.create("x"), &none).await.expect_err("nothing comes");
        assert!(error.is_temporary() && error.to_string().contains("ended too early"), "{error}");
    }
}

#[tokio::test]
async fn a_file_that_is_shorter_than_what_is_here_already_is_another_one() {
    let (server, client) = start(Settings::default()).await;
    server.put("/x", pattern(1000));
    let disk = Disk::new();
    disk.with("x", &pattern(5000));
    let both = || File::options().read(true).write(true).open(disk.path("x")).expect("a file");
    for (size, file) in [(Some(1000), disk.append("x")), (Some(1000), both()), (None, disk.append("x")), (None, both()), (Some(9000), both())] {
        let error = client.download("/x", size, 5000, file, &none).await.expect_err("it is another file");
        assert!(error.to_string().contains("not the beginning of this file"), "{size:?}: {error}");
        assert!(disk.read("x") == pattern(5000), "nothing was touched");
    }
}

#[tokio::test]
async fn a_download_goes_on_where_it_was() {
    let bytes = pattern(700_000);
    // With REST, and with servers that do not know it and send everything once more.
    for features in [vec!["REST STREAM", "SIZE"], vec!["SIZE"]] {
        let (server, client) = start(Settings { features, ..Settings::default() }).await;
        server.put("/x", bytes.clone());
        let disk = Disk::new();
        for from in [1, 262_144, 699_999] {
            disk.with("x", &bytes[..from]);
            let reports = Reports::default();
            let end = client.download("/x", Some(700_000), from as u64, disk.append("x"), &|value| reports.note(value)).await.expect("a download");
            assert_eq!(end, 700_000);
            assert!(disk.read("x") == bytes, "from {from}");
            assert!(reports.all().iter().all(|value| *value > from as u64));
            // When the file can be read as well, it is checked that it fits.
            disk.with("x", &bytes[..from]);
            let both = || File::options().read(true).write(true).open(disk.path("x")).expect("a file");
            client.download("/x", Some(700_000), from as u64, both(), &none).await.expect("a download");
            assert!(disk.read("x") == bytes, "from {from}");
            disk.with("x", &vec![7; from]);
            let error = client.download("/x", Some(700_000), from as u64, both(), &none).await.expect_err("it is something else");
            assert!(error.to_string().contains("not the beginning of this file"), "{error}");
        }
        server.forget_commands();
        assert_eq!(client.download("/x", Some(700_000), 700_000, disk.append("x"), &none).await.expect("nothing to do"), 700_000);
        assert_eq!(server.count("RETR"), 0);
        // And from the beginning again, where the offset of the last time must not play a role.
        client.download("/x", Some(700_000), 0, disk.create("x"), &none).await.expect("a download");
        assert!(disk.read("x") == bytes);
    }
}

#[tokio::test]
async fn a_break_in_the_middle_is_repaired_without_a_word() {
    for security in [Security::None, Security::Explicit] {
        for act in [Act::Cut(200_000), Act::Stall(200_000)] {
            let (server, client) = start(Settings { security, rule: once(|_, line| is("RETR")(line), act), ..Settings::default() }).await;
            let (disk, bytes) = (Disk::new(), pattern(900_000));
            server.put("/x", bytes.clone());
            client.download("/x", Some(900_000), 0, disk.create("x"), &none).await.expect("a download");
            assert!(disk.read("x") == bytes);
            assert_eq!(server.count("RETR"), 2);
            assert!(server.commands().iter().any(|(_, line)| line.starts_with("REST ") && line != "REST 0"), "it went on where it was");
        }
    }
}

#[tokio::test]
async fn what_is_on_the_disk_can_be_continued_after_an_error() {
    let (server, client) = start(Settings { rule: rule(|_, line| is("RETR")(line).then_some(Act::Cut(300_000))), ..Settings::default() }).await;
    let (disk, bytes) = (Disk::new(), pattern(3 * MIB));
    server.put("/x", bytes.clone());
    let mut from = 0;
    let mut tries = 0;
    disk.create("x");
    while from < bytes.len() as u64 {
        let reports = Reports::default();
        let result = client.download("/x", Some(bytes.len() as u64), from, disk.append("x"), &|value| reports.note(value)).await;
        let there = disk.read("x");
        assert_eq!(reports.all().last(), Some(&(there.len() as u64)));
        assert!(there[..] == bytes[..there.len()]);
        if let Err(error) = result { assert!(error.is_temporary(), "{error}"); }
        from = there.len() as u64;
        tries += 1;
        assert!(tries < 20);
    }
}

#[tokio::test]
async fn a_lost_control_connection_does_not_spoil_a_complete_file() {
    let (server, client) = start(Settings { rule: rule(|_, line| is("RETR")(line).then_some(Act::Vanish)), ..Settings::default() }).await;
    let (disk, bytes) = (Disk::new(), pattern(900_000));
    server.put("/x", bytes.clone());
    client.download("/x", Some(900_000), 0, disk.create("x"), &none).await.expect("everything has arrived");
    assert!(disk.read("x") == bytes);
    // An upload that was not confirmed, on the other hand, may be incomplete.
    let (server, client) = start(Settings { rule: rule(|_, line| is("STOR")(line).then_some(Act::Vanish)), ..Settings::default() }).await;
    let error = client.upload(disk.with("y", &bytes), 0, 900_000, "/y", &none).await.expect_err("no confirmation");
    assert!(error.is_temporary() && error.to_string().contains("connection lost"), "{error}");
    drop(server);
}

#[tokio::test]
async fn errors_of_a_download_are_told_as_they_are() {
    let (server, client) = start(Settings { rule: rule(|_, line| (line == "RETR /odd").then(|| Act::Say("551 Checksum of the page is wrong".into()))), ..Settings::default() }).await;
    let disk = Disk::new();
    let error = client.download("/nothing", None, 0, disk.create("x"), &none).await.expect_err("no file");
    assert!(matches!(error, FtpError::NotFound(_)), "{error}");
    let error = client.download("/nothing", Some(10), 0, disk.create("x"), &none).await.expect_err("no file");
    assert!(matches!(error, FtpError::NotFound(_)), "{error}");
    server.put("/odd", *b"x");
    let error = client.download("/odd", Some(1), 0, disk.create("x"), &none).await.expect_err("a refusal");
    assert!(matches!(&error, FtpError::Server { code: 551, .. }) && error.to_string().contains("Checksum"), "{error}");
    server.put("/x", pattern(500_000));
    disk.create("x");
    let locked = File::open(disk.path("x")).expect("a file");
    let error = client.download("/x", None, 0, locked, &none).await.expect_err("it cannot be written");
    assert!(matches!(error, FtpError::Local(_)), "{error}");
    client.download("/x", None, 0, disk.create("x"), &none).await.expect("the client goes on");
}

#[tokio::test]
async fn an_empty_file_and_one_of_another_size_are_copied_as_they_are() {
    let (server, client) = start(Settings::default()).await;
    let disk = Disk::new();
    server.put("/empty", *b"");
    assert_eq!(client.download("/empty", Some(0), 0, disk.create("x"), &none).await.expect("a download"), 0);
    assert_eq!(client.upload(disk.with("x", b""), 0, 0, "/x", &none).await.expect("an upload"), 0);
    assert!(server.bytes("/x").expect("a file").is_empty());
    // It has grown or shrunk since the folder was listed.
    server.put("/x", pattern(400_000));
    for said in [0, 100, 399_999, 400_001, 1_000_000] {
        disk.with("x", &pattern(500_000));
        assert_eq!(client.download("/x", Some(said), 0, disk.append("x"), &none).await.expect("a download"), 400_000);
        assert!(disk.read("x") == pattern(400_000), "what was there before is gone");
    }
}

#[tokio::test]
async fn an_upload_goes_on_where_the_server_is() {
    let bytes = pattern(900_000);
    let refuse_rest = || rule(|_, line| is("REST")(line).then(|| Act::Say("502 REST not implemented".into())));
    let refuse_both = || rule(|_, line| (is("REST")(line) || is("APPE")(line)).then(|| Act::Say("502 Not implemented".into())));
    let ignore_rest = || rule(|_, line| is("REST")(line).then(|| Act::Say("350 Of course".into())));
    // ProFTPD as it comes: it speaks of a place in the file and refuses the upload itself.
    let place = std::sync::atomic::AtomicBool::new(false);
    let refuse_upload = rule(move |_, line| {
        if is("REST")(line) { place.store(line != "REST 0", std::sync::atomic::Ordering::SeqCst); }
        let refused = is("APPE")(line) || is("STOR")(line) && place.load(std::sync::atomic::Ordering::SeqCst);
        refused.then(|| Act::Say("451 x: Append/Restart not permitted, try again".into()))
    });
    for (name, act) in [("REST", None), ("APPE", refuse_rest()), ("nothing", refuse_both()), ("lies", ignore_rest()), ("no upload", refuse_upload)] {
        // The server has less than was handed over, the same, and more, and exactly half of it.
        for (there, from) in [(200_000, 400_000), (400_000, 400_000), (500_000, 400_000), (450_000, 450_000)] {
            let (server, client) = start(Settings { rule: act.clone(), ..Settings::default() }).await;
            server.put("/x", &bytes[..there]);
            let (disk, reports) = (Disk::new(), Reports::default());
            client.upload(disk.with("x", &bytes), from, 900_000, "/x", &|value| reports.note(value)).await.expect("an upload");
            assert!(*server.bytes("/x").expect("a file") == bytes, "{name}, {there} of {from}");
            assert_eq!(reports.all().last(), Some(&900_000));
            if name == "REST" { assert!(reports.all()[0] >= from.min(there as u64), "nothing was sent twice"); }
        }
    }
}

#[tokio::test]
async fn a_file_that_the_lost_login_still_holds_open_is_only_a_matter_of_time() {
    // As a Windows server answers until it has noticed that the old line is gone.
    let left = std::sync::atomic::AtomicUsize::new(4);
    let held = rule(move |_, line| {
        let refused = (is("STOR")(line) || is("APPE")(line)) && left.fetch_update(std::sync::atomic::Ordering::SeqCst, std::sync::atomic::Ordering::SeqCst, |left| left.checked_sub(1)).is_ok();
        refused.then(|| Act::Say("550 The process cannot access the file because it is being used by another process.".into()))
    });
    let (server, client) = start(Settings { rule: held, ..Settings::default() }).await;
    let (disk, bytes, reports) = (Disk::new(), pattern(900_000), Reports::default());
    server.put("/x", &bytes[..800_000]);
    let mut tries = 0;
    loop {
        tries += 1;
        match client.upload(disk.with("x", &bytes), 800_000, 900_000, "/x", &|value| reports.note(value)).await {
            Ok(_) => break,
            Err(error) => assert!(error.is_temporary() && !error.is_refusal(), "{error}"),
        }
        assert_eq!(server.bytes("/x").expect("a file").len(), 800_000, "what has arrived stays");
    }
    assert!(tries > 1 && *server.bytes("/x").expect("a file") == bytes);
    assert!(reports.all().iter().all(|value| *value >= 800_000), "nothing was sent twice");
    // It says nothing about whether a name is free either.
    server.misbehave(rule(|_, line| is("MLST")(line).then(|| Act::Say("550 The file is in use".into()))));
    let error = client.upload_new(disk.with("y", b"y"), 1, "/x", None, &none).await.expect_err("nobody knows");
    assert!(error.is_temporary(), "{error}");
}

#[tokio::test]
async fn a_download_that_breaks_off_before_its_first_byte_is_not_another_file() {
    for (act, security) in [(Act::Cut(0), Security::None), (Act::Cut(0), Security::Explicit), (Act::Say("451 Try again".into()), Security::None)] {
        let (server, client) = start(Settings { rule: once(|_, line| is("RETR")(line), act), security, ..Settings::default() }).await;
        let (disk, bytes, reports) = (Disk::new(), pattern(700_000), Reports::default());
        server.put("/x", bytes.clone());
        disk.with("x", &bytes[..300_000]);
        let file = File::options().read(true).write(true).open(disk.path("x")).expect("a file");
        client.download("/x", Some(700_000), 300_000, file, &|value| reports.note(value)).await.expect("a download");
        assert!(disk.read("x") == bytes);
        assert!(reports.all().iter().all(|value| *value >= 300_000));
    }
}

#[tokio::test]
async fn a_piece_from_the_middle_can_be_read() {
    let (server, client) = start(Settings::default()).await;
    let bytes = pattern(900_000);
    server.put("/x", bytes.clone());
    for (from, most, end) in [(0, 10, 10), (100, 70_000, 70_100), (899_000, 1000, 900_000), (899_000, 5000, 900_000), (900_000, 10, 900_000)] {
        assert!(client.read_from("/x", from as u64, most).await.expect("a piece") == bytes[from..end], "{from}, {most}");
    }
    let (server, client) = start(Settings { features: vec!["SIZE"], ..Settings::default() }).await;
    server.put("/x", bytes);
    let error = client.read_from("/x", 10, 10).await.expect_err("it begins only at the front");
    assert!(error.is_refusal(), "{error}");
}

#[tokio::test]
async fn a_new_file_takes_the_place_of_nothing() {
    let unknown = || rule(|_, line| is("MLST")(line).then(|| Act::Say("502 Not today".into())));
    let ways = [(Settings::default().features, None), (vec!["EPSV", "SIZE", "MDTM"], None), (vec!["EPSV"], None), (Settings::default().features, unknown())];
    for (features, act) in ways {
        let what = format!("{features:?}, {}", act.is_some());
        let (server, client) = start(Settings { features, rule: act, ..Settings::default() }).await;
        let disk = Disk::new();
        server.put("/file", *b"somebody else's");
        server.set("/link", Item::Link("/file".into()));
        server.set("/folder", Item::Folder);
        // Twice: the second time the port for the data is known already.
        for n in 0..2 {
            for name in ["/file", "/link"] {
                let error = client.upload_new(disk.with("x", b"mine"), 4, name, Some(MODIFIED), &none).await.expect_err("the name is taken");
                assert!(matches!(&error, FtpError::Exists(path) if path == name) && !error.is_temporary(), "{what}: {error}");
            }
            assert_eq!(server.count("STOR"), n, "{what}");
            let name = format!("/new {n}");
            client.upload_new(disk.with("x", b"mine"), 4, &name, Some(1_700_000_000), &none).await.expect("an upload");
            assert_eq!(server.bytes(&name).expect("a file")[..], b"mine"[..], "{what}");
        }
        assert!(client.upload_new(disk.with("x", b"mine"), 4, "/folder", None, &none).await.is_err(), "{what}");
        assert_eq!(server.bytes("/file").expect("a file")[..], b"somebody else's"[..], "{what}");
        assert!(matches!(server.item("/link"), Some(Item::Link(_))) && matches!(server.item("/folder"), Some(Item::Folder)), "{what}");
        assert_eq!(client.list("/").await.expect("a listing").len(), 5, "{what}");
    }
}

#[tokio::test]
async fn an_empty_file_that_the_first_try_has_left_is_no_other_file() {
    for (left, taken) in [(&b""[..], false), (b"somebody else's", true)] {
        // The first question comes before the upload, the server makes a file for it, and then it has no use for the connection.
        let (free, refused) = (std::sync::atomic::AtomicBool::new(false), std::sync::atomic::AtomicBool::new(false));
        let first = |flag: &std::sync::atomic::AtomicBool| !flag.swap(true, std::sync::atomic::Ordering::SeqCst);
        let act = rule(move |_, line| match line {
            "MLST /x" if first(&free) => Some(Act::Say("550 No such file or directory".into())),
            "STOR /x" if first(&refused) => Some(Act::Say("425 Cannot open a data connection".into())),
            _ => None,
        });
        let (server, client) = start(Settings { rule: act, ..Settings::default() }).await;
        server.put("/x", left);
        let result = Box::pin(client.upload_new(Disk::new().with("x", b"mine"), 4, "/x", None, &none)).await;
        assert_eq!(matches!(result, Err(FtpError::Exists(_))), taken, "{result:?}");
        assert_eq!(server.bytes("/x").expect("a file")[..], if taken { left } else { b"mine" }[..]);
    }
}

#[tokio::test]
async fn the_question_whether_a_name_is_free_takes_no_time_of_its_own() {
    let line = Line { round_trip: millis(200), ..Line::default() };
    let server = TestServer::start(Settings { line, ..Settings::default() }).await;
    let client = FtpClient::connect_with(crate::FtpOptions { connections: 1, ..server.options() }, quick()).await.expect("a login");
    let disk = Disk::new();
    // The first one finds out how data connections work here.
    client.upload_new(disk.with("x", b"mine"), 4, "/first", None, &none).await.expect("an upload");
    let mut took = Vec::new();
    for new in [false, true] {
        client.stat("/first").await.expect("a file");
        let (file, begun) = (disk.with("x", b"mine"), Instant::now());
        if new { client.upload_new(file, 4, "/new", None, &none).await } else { client.upload(file, 0, 4, "/old", &none).await }.expect("an upload");
        took.push(begun.elapsed());
    }
    assert!(took[1] < took[0] + millis(100), "{took:?}");
}

#[tokio::test]
async fn a_finished_upload_is_not_sent_again() {
    let (server, client) = start(Settings::default()).await;
    server.put("/x", pattern(1000));
    let disk = Disk::new();
    assert_eq!(client.upload(disk.with("x", &pattern(1000)), 1000, 1000, "/x", &none).await.expect("nothing to do"), 1000);
    assert_eq!(server.count("STOR") + server.count("APPE"), 0);
    // It is gone, although it was handed over completely.
    client.remove_file("/x").await.expect("gone");
    client.upload(disk.with("x", &pattern(1000)), 1000, 1000, "/x", &none).await.expect("an upload");
    assert!(*server.bytes("/x").expect("a file") == pattern(1000));
}

#[tokio::test]
async fn a_full_disk_ends_an_upload_at_once() {
    for security in [Security::None, Security::Explicit] {
        let (_server, client) = start(Settings { security, rule: rule(|_, line| is("STOR")(line).then_some(Act::Full(300_000))), ..Settings::default() }).await;
        let disk = Disk::new();
        let (reports, size) = (Reports::default(), 12 * MIB);
        let error = client.upload(disk.with("x", &pattern(size)), 0, size as u64, "/x", &|value| reports.note(value)).await.expect_err("no space");
        assert!(matches!(error, FtpError::NoSpace(_)) && !error.is_temporary(), "{error}");
        client.list("/").await.expect("the client goes on");
    }
}

#[tokio::test]
async fn an_upload_that_breaks_is_no_success() {
    for (act, text) in [(Act::Cut(300_000), "426"), (Act::Say("550 Permission denied".into()), "permission denied"), (Act::HangUp, "connection lost"), (Act::Stall(0), "timed out")] {
        let (_server, client) = start(Settings { rule: rule(move |_, line| is("STOR")(line).then(|| act.clone())), ..Settings::default() }).await;
        let disk = Disk::new();
        let size = 6 * MIB;
        let error = client.upload(disk.with("x", &pattern(size)), 0, size as u64, "/x", &none).await.expect_err("it broke");
        assert!(error.to_string().contains(text) || (text == "426" && error.to_string().contains("connection lost")), "{error}");
    }
}

#[tokio::test]
async fn a_local_file_that_is_too_short_is_no_success() {
    let (server, client) = start(Settings::default()).await;
    let disk = Disk::new();
    let error = client.upload(disk.with("x", &pattern(400_000)), 0, 500_000, "/x", &none).await.expect_err("there is not so much");
    assert!(matches!(error, FtpError::Local(_)), "{error}");
    until("the server has noticed", || server.bytes("/x").is_none_or(|bytes| bytes.len() <= 400_000)).await;
    client.list("/").await.expect("the client goes on");
}

#[tokio::test]
async fn short_files_are_read_and_written_in_memory() {
    for security in [Security::None, Security::Explicit] {
        let (server, client) = start(Settings { security, ..Settings::default() }).await;
        for size in [0, 5, 700_000] {
            client.write("/x", &pattern(size)).await.expect("a file");
            assert!(*server.bytes("/x").expect("a file") == pattern(size));
            assert!(client.read("/x", 1_000_000).await.expect("a file") == pattern(size));
        }
        // Only the beginning, and then something else at once.
        assert!(client.read("/x", 1000).await.expect("a file") == pattern(700_000)[..1000]);
        assert!(client.read("/x", 0).await.expect("a file").is_empty());
        assert_eq!(client.list("/").await.expect("a listing").len(), 1);
        assert!(matches!(client.read("/nothing", 10).await, Err(FtpError::NotFound(_))));
        // What is not complete is read once more and otherwise is an error.
        server.misbehave(once(|_, line| is("RETR")(line), Act::Short(300)));
        assert!(client.read("/x", 1_000_000).await.expect("a file") == pattern(700_000));
        server.misbehave(rule(|_, line| is("RETR")(line).then_some(Act::Short(300))));
        let error = client.read("/x", 1_000_000).await.expect_err("something is missing");
        assert!(error.to_string().contains("ended too early"), "{error}");
        server.misbehave(rule(|_, line| is("STOR")(line).then_some(Act::Full(0))));
        assert!(matches!(client.write("/y", &pattern(700_000)).await, Err(FtpError::NoSpace(_))));
    }
}

#[tokio::test]
async fn many_uploads_use_several_connections() {
    let (server, client) = start(Settings { security: Security::Explicit, line: Line { round_trip: millis(10), ..Line::default() }, ..Settings::default() }).await;
    let disk = &Disk::new();
    let client = &client;
    futures_util::future::join_all((0..60).map(|n| async move {
        let bytes = pattern(10_000 + n);
        client.upload(disk.with(&n.to_string(), &bytes), 0, bytes.len() as u64, &format!("/{n}"), &none).await.expect("an upload");
    })).await;
    for n in 0..60 { assert!(*server.bytes(&format!("/{n}")).expect("a file") == pattern(10_000 + n)); }
    assert!(server.most_logins() >= 4, "{}", server.most_logins());
}

#[tokio::test]
async fn silence_ends_with_an_error_that_says_so() {
    for command in ["MLSD", "RETR", "SIZE"] {
        let (server, client) = start(Settings { rule: rule(move |_, line| is(command)(line).then_some(Act::Ignore)), ..Settings::default() }).await;
        server.put("/x", *b"x");
        let disk = Disk::new();
        let error = match command {
            "MLSD" => client.list("/").await.map(drop),
            "RETR" => client.download("/x", Some(1), 0, disk.create("x"), &none).await.map(drop),
            _ => client.download("/x", None, 0, disk.create("x"), &none).await.map(drop),
        }.expect_err("nobody answers");
        assert!(matches!(error, FtpError::Timeout(_)) && error.is_temporary() && error.to_string().contains("timed out"), "{command}: {error}");
    }
}
