//! The window with an FTP server on the other side.

use super::tests::{click_button, remote_listed, sftp_tab, wait_for, Window};
use super::*;
use egui_kittest::kittest::Queryable;
use ftp_client::testing::{Item, Settings, TestServer, MODIFIED};
use ftp_client::{FtpClient, FtpOptions};

struct Rig {
    harness: egui_kittest::Harness<'static, Window>,
    server: TestServer,
    folder: tempfile::TempDir,
    _rt: tokio::runtime::Runtime,
}

impl Rig {
    fn new(prepare: impl FnOnce(&TestServer)) -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("here")).unwrap();
        let core = Core::new(crate::paths::Paths::under(&folder.path().join("cfg")), rt.handle().clone(), std::sync::mpsc::channel().0).unwrap();
        let server = rt.block_on(TestServer::start(Settings::default()));
        prepare(&server);
        let options = FtpOptions { connections: core.transfers().ftp_connections(), ..server.options() };
        let backend = Box::pin(async move { FtpClient::connect(options).await.map(RemoteFilesystem::from_ftp).map_err(|e| ssh_transport::TransportError::Protocol(e.to_string())) });
        let mut tab = SftpTab::open_server(core, rt.handle(), egui::Context::default(), "files".into(), "FTPS", None, backend, Box::new(|result| assert!(result.is_ok(), "{result:?}")));
        tab.go_local(folder.path().join("here"), false);
        let window = Window::new(tab.session_id, "files".into(), crate::session_windows::SessionView::Sftp(Box::new(tab)));
        let harness = egui_kittest::Harness::builder().with_size([1100.0, 680.0]).build_ui_state(
            |ui, window: &mut Window| {
                crate::theme::install_fonts(ui.ctx());
                let _ = window.show(ui.ctx(), &egui::FontId::monospace(14.0));
            },
            window,
        );
        let mut rig = Self { harness, server, folder, _rt: rt };
        wait_for(&mut rig.harness, "the first listing", &|tab| { let s = lock(&tab.shared); s.client.is_some() && !s.loading });
        rig
    }

    fn here(&self, name: &str) -> PathBuf { self.folder.path().join("here").join(name) }

    fn copy(&mut self, side: Side, name: &str) {
        let tab = sftp_tab(&mut self.harness);
        let row = tab.rows(side).into_iter().find(|row| row.name == name).unwrap_or_else(|| panic!("{name} is not in the list"));
        tab.transfer_row(side, row, None);
    }

    fn all_done(&mut self, count: usize) {
        let queue = sftp_tab(&mut self.harness).queue.clone();
        wait_for(&mut self.harness, "the copies", &|_| queue.jobs().iter().filter(|job| job.state == JobState::Done).count() == count);
    }
}

fn right_click(h: &mut egui_kittest::Harness<'static, Window>, name: &str) {
    h.get_by_label(name).click_secondary();
    h.run_steps(2);
}

#[test]
fn files_and_folders_go_both_ways_over_ftp() {
    let mut rig = Rig::new(|server| {
        server.put("/readme.txt", *b"from the server");
        server.set("/site", Item::Folder);
        server.set("/site/img", Item::Folder);
        server.put("/site/index.html", *b"<p>hello</p>");
        server.put("/site/img/logo.svg", *b"<svg/>");
    });
    rig.copy(Side::Remote, "readme.txt");
    rig.copy(Side::Remote, "site");
    rig.all_done(2);
    assert_eq!(std::fs::read(rig.here("readme.txt")).unwrap(), b"from the server");
    assert_eq!(std::fs::read(rig.here("site").join("img").join("logo.svg")).unwrap(), b"<svg/>");
    let modified = std::fs::metadata(rig.here("readme.txt")).unwrap().modified().unwrap();
    assert_eq!(modified, std::time::UNIX_EPOCH + std::time::Duration::from_secs(MODIFIED as u64), "the date is kept");

    std::fs::write(rig.here("new.txt"), b"from here").unwrap();
    std::fs::create_dir(rig.here("more")).unwrap();
    std::fs::write(rig.here("more").join("a.txt"), b"a").unwrap();
    sftp_tab(&mut rig.harness).refresh(Side::Local);
    wait_for(&mut rig.harness, "the local list", &|tab| tab.local.iter().any(|entry| entry.name == "more"));
    rig.copy(Side::Local, "new.txt");
    rig.copy(Side::Local, "more");
    rig.all_done(4);
    assert_eq!(**rig.server.bytes("/new.txt").unwrap(), *b"from here");
    assert_eq!(**rig.server.bytes("/more/a.txt").unwrap(), *b"a");
    // The list is read again by itself.
    wait_for(&mut rig.harness, "the uploads in the list", &|tab| remote_listed(tab, "new.txt") && remote_listed(tab, "more"));
}

#[test]
fn a_file_that_is_there_already_is_asked_about_over_ftp() {
    let mut rig = Rig::new(|server| server.put("/notes.txt", *b"the old text"));
    std::fs::write(rig.here("notes.txt"), b"the new text").unwrap();
    sftp_tab(&mut rig.harness).refresh(Side::Local);
    wait_for(&mut rig.harness, "the local list", &|tab| tab.local.iter().any(|entry| entry.name == "notes.txt"));
    rig.copy(Side::Local, "notes.txt");
    let queue = sftp_tab(&mut rig.harness).queue.clone();
    wait_for(&mut rig.harness, "the question", &|_| queue.jobs().iter().any(|job| job.state == JobState::TargetExists));
    rig.harness.run_steps(2);
    rig.harness.get_by_label("File already exists");
    assert_eq!(**rig.server.bytes("/notes.txt").unwrap(), *b"the old text", "nothing is written before the answer");
    click_button(&mut rig.harness, "Replace file");
    rig.all_done(1);
    assert_eq!(**rig.server.bytes("/notes.txt").unwrap(), *b"the new text");
}

#[test]
fn files_on_an_ftp_server_are_renamed_and_folders_deleted_with_all_that_is_in_them() {
    let mut rig = Rig::new(|server| {
        server.put("/draft.txt", *b"d");
        server.set("/old", Item::Folder);
        server.set("/old/deep", Item::Folder);
        server.put("/old/one.txt", *b"1");
        server.put("/old/deep/two.txt", *b"2");
    });
    let h = &mut rig.harness;
    wait_for(h, "the list", &|tab| remote_listed(tab, "old"));
    right_click(h, "draft.txt");
    click_button(h, "Rename");
    h.event(egui::Event::Text("final".into()));
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    wait_for(h, "the new name", &|tab| remote_listed(tab, "final.txt") && !remote_listed(tab, "draft.txt"));
    assert!(rig.server.item("/final.txt").is_some() && rig.server.item("/draft.txt").is_none());

    let h = &mut rig.harness;
    right_click(h, "old");
    click_button(h, "Delete");
    wait_for(h, "the count", &|tab| matches!(&tab.dialog, Some(Dialog::Delete(deletion)) if deletion.question().1.is_none()));
    h.get_by_label_contains("with everything in it? 2 files, 2 folders, 2 B");
    click_button(h, "Delete");
    wait_for(h, "the folder to go", &|tab| { let s = lock(&tab.shared); !s.loading && !s.remote.iter().any(|entry| entry.name == "old") });
    for gone in ["/old", "/old/deep", "/old/one.txt", "/old/deep/two.txt"] { assert!(rig.server.item(gone).is_none(), "{gone}"); }
    assert!(rig.server.item("/final.txt").is_some());
}

#[test]
fn rights_changed_by_somebody_else_meanwhile_stay_when_several_files_get_one_more() {
    let file = |mode| Item::File { bytes: Arc::new(b"x".to_vec()), modified: MODIFIED, mode };
    let mut rig = Rig::new(|server| for name in ["/a.sh", "/b.sh"] { server.set(name, file(0o755)); });
    let h = &mut rig.harness;
    let tab = sftp_tab(h);
    tab.mark_all(Side::Remote);
    let rows = tab.selected_rows(Side::Remote);
    assert_eq!(rows.len(), 2);
    tab.permissions_dialog(Side::Remote, rows);
    h.run_steps(2);
    // The list on screen still says 755.
    rig.server.set("/a.sh", file(0o640));
    h.get_by_role_and_label(egui::accesskit::Role::CheckBox, "Group write").click();
    h.run_steps(2);
    click_button(h, "Apply permissions");
    wait_for(h, "the change", &|tab| tab.dialog.is_none());
    let modes = ["/a.sh", "/b.sh"].map(|name| match rig.server.item(name) { Some(Item::File { mode, .. }) => mode, other => panic!("{other:?}") });
    assert_eq!(modes.map(|mode| format!("{mode:o}")), ["660", "775"]);
}

#[test]
fn a_window_that_closes_hangs_up_on_the_ftp_server() {
    let mut rig = Rig::new(|server| server.put("/a.txt", *b"a"));
    rig.copy(Side::Remote, "a.txt");
    rig.all_done(1);
    assert!(rig.server.logins() > 0);
    let Rig { harness, server, folder: _folder, _rt } = rig;
    drop(harness);
    let begun = std::time::Instant::now();
    while server.logins() > 0 {
        assert!(begun.elapsed() < std::time::Duration::from_secs(10), "{} connections are still open", server.logins());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}
