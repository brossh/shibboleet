//! Two servers in one window: the server "props" on the right, "backup" on the left.

use super::tests::{click_button, connected, remote_listed, sftp_tab, wait_for, Connected, Window};
use super::*;
use crate::remote_fs::Place;
use egui::accesskit::Role;
use egui_kittest::kittest::{NodeT, Queryable};
use ssh_transport::testing::{self, remote_path};
use std::time::Duration;

type Harness = egui_kittest::Harness<'static, Window>;

/// The window and a second saved server, whose files are in `left`.
fn two(prepare: impl FnOnce(&Path, &Path)) -> (Connected, PathBuf) {
    let mut left = PathBuf::new();
    let mut c = connected(|root| {
        left = root.with_file_name("backup");
        std::fs::create_dir(&left).unwrap();
        prepare(root, &left);
    });
    let port = c._rt.block_on(testing::spawn_server_with_home(&left));
    let core = sftp_tab(&mut c.harness).core.clone();
    core.save_profile(
        vault_core::Profile {
            certificate: None, name: "backup".into(), host: "127.0.0.1".into(), port, user: "u".into(),
            auth_method: vault_core::AuthMethod::Password, secret_id: None, forwarding: vec![], terminal: Default::default(),
        },
        Some(testing::PASSWORD), None,
    ).unwrap();
    // The login asks nobody about the key of this server.
    c._rt.block_on(async {
        let live = core.login("backup", Some(ssh_transport::HostKeyPolicy::TrustOnFirstUse)).await.unwrap();
        core.close_session(live.id).await.unwrap();
    });
    (c, left)
}

fn left(tab: &mut SftpTab) -> &mut SftpTab { tab.left_tab_mut().expect("the left panel") }

fn left_shows(tab: &mut SftpTab, name: &str) -> bool { tab.left_tab_mut().is_some_and(|tab| remote_listed(tab, name)) }

/// Choose the second server in the menu of the left panel.
fn choose(h: &mut Harness, folder: &Path, name: &str) {
    click_button(h, "Local files");
    h.run_steps(3);
    click_button(h, "backup");
    wait_for(h, "the other server", &|tab| tab.left_tab().is_some_and(|tab| lock(&tab.shared).settled()));
    let folder = remote_path(folder);
    sftp_tab(h).left_tab_mut().unwrap().go_remote(folder, true);
    wait_for(h, name, &|tab| left_shows(tab, name));
    h.run_steps(3);
}

fn finished(h: &mut Harness, count: usize) {
    wait_for(h, &format!("copy {count}"), &|tab| tab.queue_jobs().iter().filter(|job| job.state.finished()).count() >= count);
    let tab = sftp_tab(h);
    assert!(tab.queue_jobs().iter().all(|job| job.state == JobState::Done), "{:?}", tab.queue_jobs());
}

/// Drag from one text to a place, as a hand does.
fn drag(h: &mut Harness, name: &str, to: egui::Pos2) {
    let from = h.get_by_label(name).rect().center();
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    h.hover_at(from);
    h.run_steps(1);
    h.event(button(from, true));
    h.run_steps(1);
    for part in [0.2, 0.6, 1.0] { h.hover_at(from.lerp(to, part)); h.run_steps(1); }
    h.event(button(to, false));
    h.run_steps(3);
}

#[test]
fn a_saved_server_opens_in_the_left_panel_and_files_are_dragged_both_ways() {
    let (mut c, there) = two(|right, left| {
        std::fs::write(right.join("right.txt"), b"from the right").unwrap();
        std::fs::create_dir(right.join("kept")).unwrap();
        std::fs::write(right.join("kept/b.txt"), b"a note").unwrap();
        std::fs::create_dir_all(left.join("photos/2026")).unwrap();
        std::fs::write(left.join("photos/2026/a.jpg"), b"a picture").unwrap();
        std::fs::write(left.join("left.txt"), b"from the left").unwrap();
    });
    let root = c.root.clone();
    let h = &mut c.harness;
    wait_for(h, "right.txt", &|tab| remote_listed(tab, "right.txt"));
    choose(h, &there, "left.txt");
    h.get_by_role_and_label(Role::Button, "backup");
    h.get_by_label("props");
    h.get_by_role_and_label(Role::Button, "Copy to props");
    h.get_by_role_and_label(Role::Button, "Copy to backup");
    assert!(h.query_by_label("Local files").is_none() && h.query_by_label("Local").is_none());

    let window = h.ctx.content_rect();
    drag(h, "left.txt", egui::pos2(window.right() - 150.0, 400.0));
    finished(h, 1);
    assert_eq!(std::fs::read(root.join("left.txt")).unwrap(), b"from the left");
    wait_for(h, "the new file on the right", &|tab| remote_listed(tab, "left.txt"));
    // Onto a folder of the left server.
    let photos = h.get_by_label("photos").rect().center();
    drag(h, "right.txt", photos);
    finished(h, 2);
    assert_eq!(std::fs::read(there.join("photos/right.txt")).unwrap(), b"from the right");
    // A whole folder.
    drag(h, "photos", egui::pos2(window.right() - 150.0, 400.0));
    finished(h, 3);
    assert_eq!(std::fs::read(root.join("photos/2026/a.jpg")).unwrap(), b"a picture");
    let tab = sftp_tab(h);
    let jobs = tab.queue_jobs();
    let ways: Vec<_> = jobs.iter().map(|job| (job.direction, job.other_side().starts_with("backup:"), job.folder.is_some())).collect();
    assert_eq!(ways, [(Direction::Upload, true, false), (Direction::Download, true, false), (Direction::Upload, true, true)]);
    assert!(tab.log.iter().any(|line| line.ends_with("Copied left.txt to props.")), "{:?}", tab.log);
    h.get_by_label("3 between servers · 0 uploads · 0 downloads · 0 active");
    // And a folder the other way: neither end is this computer.
    drag(h, "kept", egui::pos2(photos.x, 400.0));
    finished(h, 4);
    let ids: Vec<_> = sftp_tab(h).queue_jobs().iter().filter(|job| job.folder.is_some()).map(|job| (job.id, job.lands_here())).collect();
    assert_eq!(ids.len(), 2);
    for (id, here) in ids {
        assert!(!here);
        sftp_tab(h).queue_sel = Some(id);
        h.run_steps(3);
        h.get_by_label_contains("on the server");
        assert!(h.query_by_label_contains("on this computer").is_none());
    }
}

#[test]
fn the_button_the_clipboard_and_a_double_click_copy_between_the_panels() {
    let (mut c, there) = two(|right, left| {
        std::fs::write(right.join("right.txt"), b"from the right").unwrap();
        for name in ["one.txt", "two.txt"] { std::fs::write(left.join(name), name).unwrap(); }
        std::fs::create_dir(left.join("docs")).unwrap();
    });
    let root = c.root.clone();
    let h = &mut c.harness;
    choose(h, &there, "one.txt");
    h.get_by_label("one.txt").click();
    h.run_steps(2);
    assert_eq!(sftp_tab(h).active, Side::Local);
    click_button(h, "Copy to props");
    finished(h, 1);
    assert_eq!(std::fs::read(root.join("one.txt")).unwrap(), b"one.txt");
    wait_for(h, "one.txt on the right", &|tab| remote_listed(tab, "one.txt"));

    // A folder too goes through the clipboard.
    h.get_by_label("docs").click();
    h.run_steps(2);
    h.event(egui::Event::Copy);
    h.run_steps(2);
    h.get_by_label("right.txt").click();
    h.run_steps(2);
    assert_eq!(sftp_tab(h).active, Side::Remote);
    h.event(egui::Event::Paste(String::new()));
    h.run_steps(2);
    finished(h, 2);
    assert!(root.join("docs").is_dir());
    wait_for(h, "docs on the right", &|tab| remote_listed(tab, "docs"));

    let at = h.get_by_label("right.txt").rect().center();
    h.hover_at(at);
    // The click from before is long ago.
    h.run_steps(8);
    for _ in 0..2 {
        for pressed in [true, false] {
            h.input_mut().events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        }
    }
    h.run_steps(3);
    finished(h, 3);
    assert_eq!(std::fs::read(there.join("right.txt")).unwrap(), b"from the right");
    wait_for(h, "right.txt on the left", &|tab| left_shows(tab, "right.txt"));
}

#[test]
fn a_file_that_exists_on_the_other_server_is_asked_about_with_both_dates() {
    let (mut c, there) = two(|right, left| {
        std::fs::write(right.join("same.txt"), b"right").unwrap();
        std::fs::write(left.join("same.txt"), b"left side").unwrap();
    });
    let root = c.root.clone();
    let h = &mut c.harness;
    choose(h, &there, "same.txt");
    let row = left(sftp_tab(h)).rows(Side::Remote).into_iter().find(|row| row.name == "same.txt").unwrap();
    sftp_tab(h).transfer_between(Side::Local, vec![row], None);
    wait_for(h, "the question", &|tab| tab.open_conflict().is_some());
    h.run_steps(3);
    h.get_by_label("backup → props");
    h.get_by_label(&format!("backup:{}", remote_path(&there.join("same.txt"))));
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while h.query_by_label_contains("9 B").is_none() || h.query_by_label_contains("5 B").is_none() {
        assert!(std::time::Instant::now() < end, "the sizes on both servers are shown");
        h.run_steps(1);
        std::thread::sleep(Duration::from_millis(20));
    }
    click_button(h, "Replace file");
    finished(h, 1);
    assert_eq!(std::fs::read(root.join("same.txt")).unwrap(), b"left side");
}

#[test]
fn everything_one_can_do_with_files_works_in_the_left_panel_and_this_computer_comes_back() {
    let (mut c, there) = two(|_, left| std::fs::write(left.join("old.txt"), b"x").unwrap());
    let h = &mut c.harness;
    choose(h, &there, "old.txt");
    sftp_tab(h).compare = true;
    h.run_steps(3);
    h.get_by_label("1 only left, 0 only right, 0 differ");
    h.get_by_label("old.txt").click_secondary();
    h.run_steps(3);
    h.get_by_label("Rename").click();
    h.run_steps(3);
    let tab = left(sftp_tab(h));
    match &mut tab.dialog { Some(Dialog::Rename { to, .. }) => *to = "new.txt".into(), _ => panic!("the question for a new name") }
    h.run_steps(2);
    h.get_all_by_role_and_label(Role::Button, "Rename").last().unwrap().click();
    wait_for(h, "the new name", &|tab| left_shows(tab, "new.txt"));
    assert!(there.join("new.txt").exists());

    click_button(h, "backup");
    h.run_steps(3);
    click_button(h, "This computer");
    h.run_steps(3);
    assert!(!sftp_tab(h).has_left());
    h.get_by_label("Local files");
    h.get_by_role_and_label(Role::Button, "Download");
    assert!(sftp_tab(h).core.sessions().iter().any(|live| live.profile.name == "backup"), "the server stays connected");
}

#[test]
fn a_server_that_does_not_answer_tells_why_and_can_be_tried_again() {
    let (mut c, there) = two(|_, left| std::fs::write(left.join("a.txt"), b"x").unwrap());
    let h = &mut c.harness;
    let core = sftp_tab(h).core.clone();
    let mut profile = core.profiles().unwrap().into_iter().find(|p| p.name == "backup").unwrap();
    let port = std::mem::replace(&mut profile.port, 1);
    core.save_profile(profile.clone(), Some(testing::PASSWORD), Some("backup")).unwrap();
    sftp_tab(h).open_left("backup", None);
    h.run_steps(2);
    h.get_by_label("Connecting to backup…");
    wait_for(h, "the error", &|tab| tab.has_left() && tab.core.attempt_for("backup").is_none());
    let end = std::time::Instant::now() + Duration::from_secs(10);
    while h.query_by_label("backup could not be connected.").is_none() {
        assert!(std::time::Instant::now() < end);
        h.run_steps(1);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(h.get_by_role_and_label(Role::Button, "Copy to backup").accesskit_node().is_disabled());
    profile.port = port;
    core.save_profile(profile, Some(testing::PASSWORD), Some("backup")).unwrap();
    click_button(h, "Try again");
    wait_for(h, "the server", &|tab| tab.left_tab().is_some_and(|tab| tab.connected()));

    // The connection breaks: the panel says so, and comes back to the same folder.
    let folder = remote_path(&there);
    left(sftp_tab(h)).go_remote(folder.clone(), true);
    wait_for(h, "a.txt", &|tab| left_shows(tab, "a.txt"));
    let live = core.session(sftp_tab(h).left_session().unwrap()).unwrap();
    c._rt.block_on(async { let _ = live.session.disconnect().await; });
    let h = &mut c.harness;
    wait_for(h, "the loss", &|tab| tab.core.session(tab.left_session().unwrap()).is_none_or(|live| live.session.is_closed()));
    h.run_steps(2);
    h.get_by_label("The connection is lost.");
    click_button(h, "Reconnect");
    wait_for(h, "the same folder", &|tab| left_shows(tab, "a.txt"));
    assert_eq!(left(sftp_tab(h)).folder_of(Side::Remote), folder);
}

/// A WebDAV server with the files in `folder`, and its address.
fn webdav(c: &mut Connected, folder: &Path) -> (webdav_drive::Drive, String) {
    let tab = sftp_tab(&mut c.harness);
    let live = tab.core.session(tab.session_id).unwrap();
    let client = Arc::new(c._rt.block_on(live.session.sftp()).unwrap());
    let drive = webdav_drive::Drive::start(client, remote_path(folder), false, c._rt.handle().clone()).unwrap();
    let url = drive.address();
    (drive, url)
}

#[test]
fn a_server_without_a_profile_opens_beside_and_files_go_both_ways() {
    let mut c = connected(|root| {
        std::fs::write(root.join("right.txt"), b"from the right").unwrap();
        let there = root.with_file_name("dav");
        std::fs::create_dir_all(there.join("docs")).unwrap();
        std::fs::write(there.join("docs/plan.txt"), b"a plan").unwrap();
        std::fs::write(there.join("left.txt"), b"from the left").unwrap();
    });
    let (root, there) = (c.root.clone(), c.root.with_file_name("dav"));
    let (_drive, url) = webdav(&mut c, &there);
    let h = &mut c.harness;
    wait_for(h, "right.txt", &|tab| remote_listed(tab, "right.txt"));
    click_button(h, "Local files");
    h.run_steps(3);
    click_button(h, "Other server…");
    h.run_steps(3);
    h.get_by_label("URL").focus();
    h.run_steps(2);
    h.get_by_label("URL").type_text(&url);
    h.run_steps(2);
    click_button(h, "Connect");
    wait_for(h, "left.txt", &|tab| left_shows(tab, "left.txt"));
    h.run_steps(3);
    let window = h.ctx.content_rect();
    drag(h, "left.txt", egui::pos2(window.right() - 150.0, 400.0));
    finished(h, 1);
    assert_eq!(std::fs::read(root.join("left.txt")).unwrap(), b"from the left");
    drag(h, "docs", egui::pos2(window.right() - 150.0, 400.0));
    finished(h, 2);
    assert_eq!(std::fs::read(root.join("docs/plan.txt")).unwrap(), b"a plan");
    let docs = h.get_all_by_label("docs").map(|node| node.rect().center()).min_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
    drag(h, "right.txt", docs);
    finished(h, 3);
    assert_eq!(std::fs::read(there.join("docs/right.txt")).unwrap(), b"from the right");
    let tab = sftp_tab(h);
    let job = tab.queue_jobs()[2].clone();
    assert_eq!(tab.queue.both_servers(&job).unwrap(), ["props".to_owned(), url.clone()]);

    // Another window offers the server as well.
    let places = tab.queue.places();
    assert_eq!((places.len(), &places[0].1), (1, &url));

    // A copy goes on when something else is shown in the left panel.
    let row = Row { name: "again.txt".into(), path: remote_path(&root.join("right.txt")), size: 14, ..Row::default() };
    tab.enqueue_paused[1] = true;
    tab.transfer_between(Side::Remote, vec![row], None);
    let id = tab.queue_jobs()[3].id;
    tab.close_left();
    assert!(!tab.has_left());
    h.run_steps(3);
    sftp_tab(h).queue.start(id).unwrap();
    finished(h, 4);
    assert_eq!(std::fs::read(there.join("again.txt")).unwrap(), b"from the right");
    h.run_steps(3);
    assert!(sftp_tab(h).queue.places().is_empty(), "nothing needs the server any more");
}

#[test]
fn a_window_of_any_server_can_have_another_one_beside() {
    let (mut c, there) = two(|right, left| {
        std::fs::write(right.join("right.txt"), b"from the right").unwrap();
        std::fs::write(left.join("left.txt"), b"from the left").unwrap();
    });
    let root = c.root.clone();
    let (_drive, url) = webdav(&mut c, &root);
    let (rt, h) = (&c._rt, &mut c.harness);
    let tab = sftp_tab(h);
    let backend = crate::remote_fs::Backend::Webdav { url: url.clone(), username: String::new(), password: String::new() };
    *tab = SftpTab::open_network(tab.core.clone(), rt.handle(), tab.ctx.clone(), Place { title: url, backend, saved: None }, Box::new(|opened| assert!(opened.is_ok(), "{opened:?}")));
    wait_for(h, "right.txt", &|tab| remote_listed(tab, "right.txt"));
    choose(h, &there, "left.txt");
    let window = h.ctx.content_rect();
    drag(h, "left.txt", egui::pos2(window.right() - 150.0, 400.0));
    finished(h, 1);
    assert_eq!(std::fs::read(root.join("left.txt")).unwrap(), b"from the left");
    wait_for(h, "the new file on the right", &|tab| remote_listed(tab, "left.txt"));
    drag(h, "right.txt", egui::pos2(150.0, 400.0));
    finished(h, 2);
    assert_eq!(std::fs::read(there.join("right.txt")).unwrap(), b"from the right");
}

/// Another run of the program with the same files, and its window of the server "props".
fn restart(c: &mut Connected) -> Arc<Core> {
    let core = Core::new(crate::paths::Paths::under(&c._dir.path().join("cfg")), c._rt.handle().clone(), std::sync::mpsc::channel().0).unwrap();
    core.unlock(b"correct horse").unwrap();
    let live = c._rt.block_on(core.login("props", Some(ssh_transport::HostKeyPolicy::TrustOnFirstUse))).unwrap();
    let ctx = c.harness.ctx.clone();
    *sftp_tab(&mut c.harness) = SftpTab::open_for_profile(
        core.clone(), c._rt.handle(), ctx, live.session.clone(), live.id, "props".into(), "props".into(), remote_path(&c.root), String::new(),
        [0, 80, 100, 120, 0, 80, 100, 120], core.transfers().clone(), Box::new(|opened| assert!(opened.is_ok(), "{opened:?}")),
    );
    core
}

#[test]
fn a_saved_webdav_server_opens_after_a_restart_in_either_panel_and_its_copy_goes_on() {
    let mut c = connected(|root| {
        std::fs::write(root.join("right.txt"), b"from the right").unwrap();
        let there = root.with_file_name("dav");
        std::fs::create_dir_all(&there).unwrap();
        std::fs::write(there.join("left.txt"), b"from the left").unwrap();
    });
    let (root, there) = (c.root.clone(), c.root.with_file_name("dav"));
    let (_drive, url) = webdav(&mut c, &there);
    let before = {
        let h = &mut c.harness;
        wait_for(h, "right.txt", &|tab| remote_listed(tab, "right.txt"));
        click_button(h, "Local files");
        h.run_steps(3);
        click_button(h, "Other server…");
        h.run_steps(3);
        h.get_by_label("Save this server").click();
        h.run_steps(2);
        for (label, text) in [("URL", url.as_str()), ("Username", "anna"), ("Password", "hidden-word"), ("Name", "nas")] {
            h.get_by_label(label).focus();
            h.run_steps(2);
            h.get_by_label(label).type_text(text);
            h.run_steps(2);
        }
        click_button(h, "Connect");
        wait_for(h, "left.txt", &|tab| left_shows(tab, "left.txt"));
        let tab = sftp_tab(h);
        let core = tab.core.clone();
        assert_eq!(core.saved_servers().unwrap().iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["nas"]);
        // Something is left to do when the program ends.
        tab.enqueue_paused[0] = true;
        tab.transfer_between(Side::Local, vec![Row { name: "left.txt".into(), path: "/left.txt".into(), size: 13, ..Row::default() }], None);
        assert_eq!(tab.queue_jobs().len(), 1);
        core.transfers().save();
        core
    };
    let stored = std::fs::read_to_string(before.paths.transfers()).unwrap();
    assert!(stored.contains("left.txt") && !stored.contains("hidden-word") && !stored.contains("anna"), "{stored}");

    let core = restart(&mut c);
    let id = core.saved_servers().unwrap()[0].id.clone();
    let h = &mut c.harness;
    wait_for(h, "right.txt", &|tab| remote_listed(tab, "right.txt"));
    click_button(h, "Local files");
    h.run_steps(3);
    click_button(h, "nas");
    wait_for(h, "the saved server", &|tab| left_shows(tab, "left.txt"));
    let tab = sftp_tab(h);
    let job = tab.queue_jobs()[0].clone();
    assert_eq!(tab.queue.both_servers(&job).unwrap(), ["nas".to_owned(), "props".to_owned()]);
    tab.queue.start(job.id).unwrap();
    finished(h, 1);
    assert_eq!(std::fs::read(root.join("left.txt")).unwrap(), b"from the left");

    // On the right it is a window of its own.
    let tab = sftp_tab(h);
    let place = core.saved_place(&id).unwrap();
    *tab = SftpTab::open_network(core, c._rt.handle(), tab.ctx.clone(), place, Box::new(|opened| assert!(opened.is_ok(), "{opened:?}")));
    wait_for(h, "the saved server on the right", &|tab| remote_listed(tab, "left.txt"));
    assert_eq!(sftp_tab(h).server_name(), "nas");
}
