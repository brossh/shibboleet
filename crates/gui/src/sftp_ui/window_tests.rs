//! How the window behaves with long lists, slow servers and many transfers.

use super::tests::{click_button, connected, connected_to, remote_listed, sftp_tab, wait_for, Window};
use super::*;
use egui_kittest::kittest::{NodeT, Queryable};
use std::time::{Duration, Instant};

type Harness = egui_kittest::Harness<'static, Window>;

fn remote_file(folder: &str, name: &str, size: u64) -> RemoteEntry {
    RemoteEntry {
        name: name.into(), path: format!("{folder}/{name}"),
        stat: RemoteStat { kind: EntryKind::File, size, permissions: Some(0o644), modified: Some(1_700_000_000), modified_nanos: None, created: None, owner: None, group: None, uid: Some(0), gid: Some(0) },
    }
}

fn here(h: &mut Harness) -> String { sftp_tab(h).folder_of(Side::Remote) }

/// From now on the server is so far away.
fn far_away(h: &mut Harness, ms: u64) { lock(&sftp_tab(h).shared).slowness = Duration::from_millis(ms); }

fn loading(h: &mut Harness) -> bool { lock(&sftp_tab(h).shared).loading }

fn pass(h: &mut Harness, ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        h.step();
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn logged(tab: &SftpTab, text: &str) -> usize { tab.log.iter().filter(|line| line.contains(text)).count() }

fn wheel(h: &mut Harness, at: egui::Pos2, points: f32) {
    h.hover_at(at);
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, points), phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown, modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(20);
}

/// Names of files and lines of text on screen that begin like this, with their height.
fn visible(h: &Harness, prefix: &str) -> Vec<(String, i32)> {
    let mut found: Vec<_> = h.query_all_by(|node| match node.role() {
        egui::accesskit::Role::ListItem => node.label().is_some_and(|text| text.starts_with(prefix)),
        egui::accesskit::Role::Label => node.value().is_some_and(|text| text.starts_with(prefix)),
        _ => false,
    }).map(|node| (node.accesskit_node().label().or(node.accesskit_node().value()).unwrap_or_default(), node.rect().center().y.round() as i32)).collect();
    found.sort_by_key(|(_, y)| *y);
    found
}

#[test]
fn fifty_thousand_files_are_put_in_order_once_and_not_in_every_frame() {
    let mut c = connected(|_| {});
    let remote: Vec<RemoteEntry> = (0..50_000).map(|n| remote_file("/srv", &format!("photo {:05}.jpg", n * 7919 % 50_000), n * 17 % 90_000)).collect();
    let local: Vec<LocalEntry> = remote.iter().map(|e| LocalEntry { name: e.name.clone(), path: Path::new("here").join(&e.name), is_dir: false, size: e.stat.size, modified: None }).collect();
    let tab = sftp_tab(&mut c.harness);
    tab.local = Arc::new(local);
    lock(&tab.shared).remote = Arc::new(remote);
    tab.compare = true;
    for side in [Side::Local, Side::Remote] {
        tab.panes[side.index()].selected = Some("photo 00042.jpg".into());
        tab.settle(side);
    }
    wait_for(&mut c.harness, "the comparison", &|tab| tab.comparison().is_some_and(|found| found.only_a.is_empty()));
    c.harness.run_steps(3);
    let before = sftp_tab(&mut c.harness).shown.work();
    c.harness.run_steps(60);
    assert_eq!(sftp_tab(&mut c.harness).shown.work(), before, "without a change there is nothing to work out");
    assert!((5..60).contains(&visible(&c.harness, "photo ").len()), "only the rows on screen are built");

    // Another order is worked out one time. The rows from before are there until it is ready.
    let tab = sftp_tab(&mut c.harness);
    tab.panes[1].sort = (SortKey::Size, false);
    assert_eq!(tab.view(Side::Remote).item(0).name, "photo 00000.jpg");
    tab.settle(Side::Remote);
    assert_eq!(tab.view(Side::Remote).item(0).size, 89_999);
    c.harness.run_steps(20);
    let after = sftp_tab(&mut c.harness).shown.work();
    assert_eq!(after, [before[0], before[1] + 1, before[2], before[3] + 1, before[4]]);
}

#[test]
fn rows_on_screen_and_the_chosen_one_stay_when_the_folder_is_read_again() {
    let mut c = connected(|root| for n in 0..200 { std::fs::write(root.join(format!("file {n:03}.txt")), b"x").unwrap(); });
    let folder = here(&mut c.harness);
    wheel(&mut c.harness, egui::pos2(800.0, 300.0), -1300.0);
    let before = visible(&c.harness, "file ");
    assert!(before[0].0.as_str() > "file 040.txt" && before.len() > 5, "{before:?}");
    let chosen = before[3].0.clone();
    sftp_tab(&mut c.harness).panes[1].selected = Some(chosen.clone());
    // Ten files come above these, and one above them goes.
    for n in 0..10 { std::fs::write(c.root.join(format!("above {n}.txt")), b"x").unwrap(); }
    std::fs::remove_file(c.root.join("file 001.txt")).unwrap();
    lock(&sftp_tab(&mut c.harness).shared).touch(&format!("{folder}/above 0.txt"));
    wait_for(&mut c.harness, "the new files", &|tab| remote_listed(tab, "above 9.txt"));
    c.harness.run_steps(3);
    assert_eq!(visible(&c.harness, "file "), before);
    let tab = sftp_tab(&mut c.harness);
    assert_eq!(tab.panes[1].selected.as_deref(), Some(chosen.as_str()));
    assert!(tab.rows(Side::Remote).iter().all(|row| row.name != "file 001.txt"));
}

#[test]
fn a_finished_upload_leaves_the_folder_being_opened_alone() {
    let mut c = connected(|root| {
        std::fs::create_dir(root.join("docs")).unwrap();
        std::fs::write(root.join("docs/inside.txt"), b"x").unwrap();
    });
    let source = c._dir.path().join("new.txt");
    std::fs::write(&source, b"new").unwrap();
    let h = &mut c.harness;
    let folder = here(h);
    far_away(h, 2000);
    sftp_tab(h).go_remote(format!("{folder}/docs"), true);
    let tab = sftp_tab(h);
    tab.queue.enqueue(tab.session_id, Direction::Upload, source, format!("{folder}/new.txt"), IfExists::Overwrite, false);
    wait_for(h, "the upload", &|tab| logged(tab, "Uploaded new.txt.") == 1);
    assert!(loading(h) && here(h) == folder, "the folder is still on its way");
    wait_for(h, "the opened folder", &|tab| remote_listed(tab, "inside.txt"));
    assert_eq!(here(h), format!("{folder}/docs"));
    // The list from before the upload does not come back.
    far_away(h, 0);
    sftp_tab(h).back(Side::Remote);
    wait_for(h, "the uploaded file", &|tab| remote_listed(tab, "new.txt"));
    assert_eq!(here(h), folder);
}

#[test]
fn a_slow_list_never_takes_the_place_of_a_folder_opened_later() {
    let mut c = connected(|root| for name in ["big", "small"] { std::fs::create_dir(root.join(name)).unwrap(); });
    let h = &mut c.harness;
    let folder = here(h);
    far_away(h, 700);
    sftp_tab(h).go_remote(format!("{folder}/big"), true);
    h.run_steps(2);
    far_away(h, 0);
    sftp_tab(h).go_remote(format!("{folder}/small"), true);
    wait_for(h, "the second folder", &|tab| tab.folder_of(Side::Remote).ends_with("/small"));
    pass(h, 900);
    assert_eq!(here(h), format!("{folder}/small"));
    assert!(!loading(h));
    assert_eq!(sftp_tab(h).panes[1].back, [folder.clone()], "a folder that was never seen is not on the way back");

    // Back means: stay here, while another folder is on its way.
    far_away(h, 700);
    sftp_tab(h).go_remote(format!("{folder}/big"), true);
    h.run_steps(2);
    assert!(loading(h));
    sftp_tab(h).back(Side::Remote);
    pass(h, 900);
    assert_eq!((here(h), loading(h)), (format!("{folder}/small"), false));
    assert_eq!(sftp_tab(h).panes[1].back, [folder.clone()]);
    far_away(h, 0);
    sftp_tab(h).back(Side::Remote);
    wait_for(h, "the first folder", &|tab| tab.folder_of(Side::Remote) == folder);
    assert_eq!(sftp_tab(h).panes[1].forward, [format!("{folder}/small")]);
}

#[test]
fn a_folder_that_does_not_open_leaves_the_way_back_as_it_was() {
    let mut c = connected(|root| std::fs::create_dir(root.join("docs")).unwrap());
    let h = &mut c.harness;
    let folder = here(h);
    sftp_tab(h).go_remote(format!("{folder}/docs"), true);
    wait_for(h, "the folder", &|tab| tab.folder_of(Side::Remote).ends_with("/docs"));
    sftp_tab(h).go_remote(format!("{folder}/missing"), true);
    wait_for(h, "the error", &|tab| lock(&tab.shared).error.is_some());
    assert_eq!(here(h), format!("{folder}/docs"));
    assert_eq!(sftp_tab(h).panes[1].back, [folder]);
}

#[test]
fn a_folder_that_does_not_open_hides_no_change_in_the_one_on_screen() {
    let mut c = connected(|_| {});
    let source = c._dir.path().join("new.txt");
    std::fs::write(&source, b"new").unwrap();
    let h = &mut c.harness;
    let folder = here(h);
    far_away(h, 1500);
    sftp_tab(h).go_remote(format!("{folder}/missing"), true);
    let tab = sftp_tab(h);
    tab.queue.enqueue(tab.session_id, Direction::Upload, source, format!("{folder}/new.txt"), IfExists::Overwrite, false);
    wait_for(h, "the upload", &|tab| logged(tab, "Uploaded new.txt.") == 1);
    assert!(loading(h), "the other folder is still on its way");
    wait_for(h, "the error", &|tab| lock(&tab.shared).error.is_some());
    far_away(h, 0);
    wait_for(h, "the uploaded file", &|tab| remote_listed(tab, "new.txt"));
    assert_eq!(here(h), folder);
}

#[test]
fn a_new_name_on_this_computer_replaces_no_other_file() {
    let mut c = connected(|_| {});
    let folder = c._dir.path().join("names");
    std::fs::create_dir(&folder).unwrap();
    for name in ["a.txt", "b.txt"] { std::fs::write(folder.join(name), name).unwrap(); }
    let h = &mut c.harness;
    sftp_tab(h).go_local(folder.clone(), false);
    wait_for(h, "the local list", &|tab| tab.local.iter().any(|entry| entry.name == "b.txt"));
    let mut rename = |to: &str| {
        let from = folder.join("a.txt").display().to_string();
        sftp_tab(h).dialog = Some(Dialog::Rename { side: Side::Local, from, to: to.into(), focus: true });
        h.run_steps(3);
        click_button(h, "Rename");
    };
    rename("b.txt");
    rename("c.txt");
    wait_for(h, "the new name", &|tab| tab.local.iter().any(|entry| entry.name == "c.txt"));
    let found = |name: &str| std::fs::read_to_string(folder.join(name)).ok();
    assert_eq!((found("a.txt"), found("b.txt"), found("c.txt")), (None, Some("b.txt".into()), Some("a.txt".into())));
}

#[test]
fn many_things_are_moved_at_once_and_what_could_not_be_moved_stays_cut() {
    let mut c = connected(|root| {
        for folder in ["from", "from/inner", "to"] { std::fs::create_dir(root.join(folder)).unwrap(); }
        for n in 0..40 { std::fs::write(root.join(format!("from/{n:02}.txt")), n.to_string()).unwrap(); }
        std::fs::write(root.join("to/07.txt"), b"theirs").unwrap();
    });
    let root = c.root.clone();
    let h = &mut c.harness;
    let folder = here(h);
    sftp_tab(h).go_remote(format!("{folder}/from"), true);
    wait_for(h, "the files", &|tab| remote_listed(tab, "39.txt"));
    let tab = sftp_tab(h);
    tab.mark_all(Side::Remote);
    tab.clip_selected(Side::Remote, true);
    tab.go_remote(format!("{folder}/to"), true);
    wait_for(h, "the other folder", &|tab| remote_listed(tab, "07.txt"));
    sftp_tab(h).paste(Side::Remote);
    wait_for(h, "what is left", &|tab| tab.clip.is_some() && remote_listed(tab, "39.txt"));
    let tab = sftp_tab(h);
    assert_eq!(tab.clip.as_ref().unwrap().items, [(format!("{folder}/from/07.txt"), "07.txt".to_owned())]);
    assert!(lock(&tab.shared).error.as_ref().is_some_and(|error| error.contains("1 of 41 items were not moved.")), "{:?}", lock(&tab.shared).error);
    let left: Vec<_> = std::fs::read_dir(root.join("from")).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!((left, std::fs::read(root.join("to/07.txt")).unwrap()), (vec!["07.txt".into()], b"theirs".to_vec()), "nothing is replaced");
    assert!(root.join("to/inner").is_dir() && std::fs::read(root.join("to/21.txt")).unwrap() == b"21");
}

#[cfg(windows)]
#[test]
fn a_folder_that_became_a_junction_is_deleted_as_one() {
    let mut c = connected_to(ssh_transport::testing::windows_name(), None, |root| {
        for folder in ["thing", "outside"] { std::fs::create_dir(root.join(folder)).unwrap(); }
        std::fs::write(root.join("outside/keep.txt"), b"x").unwrap();
    });
    let root = c.root.clone();
    // The list on screen does not know yet.
    std::fs::remove_dir(root.join("thing")).unwrap();
    crate::junctions::tests::junction(&root.join("thing"), &root.join("outside"));
    let h = &mut c.harness;
    ask_to_delete(h, "thing");
    h.get_by_label_contains("It is only a link, and what it leads to stays.");
    click_button(h, "Delete");
    wait_for(h, "it to go", &|tab| !lock(&tab.shared).loading && !remote_listed(tab, "thing"));
    assert!(!root.join("thing").exists() && root.join("outside/keep.txt").exists());
}

#[cfg(windows)]
#[test]
fn a_folder_with_junctions_in_it_goes_and_what_they_lead_to_stays() {
    let mut c = connected_to(ssh_transport::testing::windows_name(), None, |root| {
        for folder in ["thing", "thing/inner", "outside", "gone"] { std::fs::create_dir(root.join(folder)).unwrap(); }
        for file in ["outside/keep.txt", "thing/a.txt", "thing/inner/b.txt"] { std::fs::write(root.join(file), b"x").unwrap(); }
        for (link, target) in [("thing/out", "outside"), ("thing/inner/dangling", "gone"), ("thing/round", "thing")] {
            crate::junctions::tests::junction(&root.join(link), &root.join(target));
        }
        std::fs::remove_dir(root.join("gone")).unwrap();
    });
    let root = c.root.clone();
    let h = &mut c.harness;
    ask_to_delete(h, "thing");
    h.get_by_label_contains("Delete the folder ");
    click_button(h, "Delete");
    wait_for(h, "it to go", &|tab| !lock(&tab.shared).loading && !remote_listed(tab, "thing"));
    assert!(!root.join("thing").exists() && root.join("outside/keep.txt").exists());
}

#[test]
fn a_run_of_uploads_reads_the_folder_about_once_a_second() {
    let mut c = connected(|_| {});
    let root = c.root.clone();
    let h = &mut c.harness;
    let folder = here(h);
    pass(h, 1100);
    let before = lock(&sftp_tab(h).shared).looks;
    let start = Instant::now();
    let (mut files, mut looks) = (0, 0);
    while start.elapsed() < Duration::from_millis(2600) || looks < 2 {
        assert!(start.elapsed() < Duration::from_secs(60), "{looks} looks for {files} files");
        std::fs::write(root.join(format!("upload {files:04}.txt")), b"x").unwrap();
        lock(&sftp_tab(h).shared).touch(&format!("{folder}/upload {files:04}.txt"));
        files += 1;
        h.step();
        assert!(!loading(h), "nothing of it is to be seen");
        std::thread::sleep(Duration::from_millis(10));
        looks = lock(&sftp_tab(h).shared).looks - before;
    }
    assert!(looks <= start.elapsed().as_secs() as usize + 2, "{looks} looks for {files} files");
    let last = format!("upload {:04}.txt", files - 1);
    wait_for(h, "the last file", &|tab| remote_listed(tab, &last));
}

#[test]
fn an_old_folder_from_the_cache_is_shown_at_once_and_read_again_behind_it() {
    let mut c = connected(|root| {
        std::fs::create_dir(root.join("docs")).unwrap();
        std::fs::write(root.join("before.txt"), b"x").unwrap();
    });
    let root = c.root.clone();
    let h = &mut c.harness;
    let folder = here(h);
    sftp_tab(h).go_remote(format!("{folder}/docs"), true);
    wait_for(h, "the folder", &|tab| tab.folder_of(Side::Remote).ends_with("/docs"));
    std::fs::write(root.join("after.txt"), b"x").unwrap();
    far_away(h, 300);
    lock(&sftp_tab(h).shared).cache.make_older(&folder, Duration::from_secs(11));
    sftp_tab(h).back(Side::Remote);
    assert!(remote_listed(sftp_tab(h), "before.txt") && here(h) == folder, "it is there without waiting");
    h.run_steps(3);
    assert!(!loading(h) && !remote_listed(sftp_tab(h), "after.txt"));
    wait_for(h, "the new file", &|tab| remote_listed(tab, "after.txt"));
}

#[test]
fn the_local_list_stays_on_screen_while_a_slow_drive_is_read() {
    let mut c = connected(|_| {});
    let [one, two] = ["one", "two"].map(|name| {
        let folder = c._dir.path().join(name);
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join(format!("{name}.txt")), b"x").unwrap();
        folder
    });
    let h = &mut c.harness;
    sftp_tab(h).go_local(one, false);
    h.run_steps(2);
    let gate = Arc::new(Mutex::new(()));
    sftp_tab(h).gate = Some(gate.clone());
    let closed = lock(&gate);
    sftp_tab(h).go_local(two.clone(), true);
    h.run_steps(3);
    assert!(h.query_by_role(egui::Role::ProgressIndicator).is_none(), "a quick drive needs no sign");
    h.get_by_label("one.txt").click();
    h.run_steps(3);
    assert_eq!(sftp_tab(h).panes[0].selected, None, "these rows are of the folder before");
    sftp_tab(h).mark_all(Side::Local);
    assert_eq!(sftp_tab(h).panes[0].selected, None, "and they are no choice in the next one");
    pass(h, 450);
    h.get_by_role(egui::Role::ProgressIndicator);
    h.get_by_label("one.txt");
    drop(closed);
    wait_for(h, "the other folder", &|tab| tab.local.iter().any(|entry| entry.name == "two.txt"));
    h.get_by_label("two.txt").click();
    h.run_steps(3);
    assert_eq!(sftp_tab(h).selected_row(Side::Local).map(|row| row.path), Some(two.join("two.txt").display().to_string()));
}

#[test]
fn a_transfer_that_works_at_the_second_try_shows_its_file() {
    let mut c = connected(|root| std::fs::write(root.join("report.txt"), b"old").unwrap());
    let source = c._dir.path().join("report.txt");
    std::fs::write(&source, b"new").unwrap();
    let root = c.root.clone();
    let h = &mut c.harness;
    let target = format!("{}/report.txt", here(h));
    let tab = sftp_tab(h);
    let id = tab.queue.enqueue(tab.session_id, Direction::Upload, source, target, IfExists::Fail, false);
    wait_for(h, "the failure", &|tab| logged(tab, "Upload of report.txt failed") == 1);
    std::fs::remove_file(root.join("report.txt")).unwrap();
    sftp_tab(h).refresh(Side::Remote);
    wait_for(h, "the folder without it", &|tab| !lock(&tab.shared).loading && !remote_listed(tab, "report.txt"));
    click_button(h, "Retry failed");
    wait_for(h, "the second try", &|tab| tab.queue.jobs().iter().any(|job| job.id == id && job.state == JobState::Done));
    wait_for(h, "the file in the list", &|tab| remote_listed(tab, "report.txt"));
    assert_eq!(logged(sftp_tab(h), "Uploaded report.txt."), 1);
}

#[test]
fn many_chosen_files_are_queued_together_with_one_line_in_the_log() {
    let mut c = connected(|root| for n in 0..120 { std::fs::write(root.join(format!("{n:03}.txt")), b"x").unwrap(); });
    let h = &mut c.harness;
    let tab = sftp_tab(h);
    tab.enqueue_paused[1] = true;
    tab.panes[1].sort = (SortKey::Name, false);
    tab.mark_all(Side::Remote);
    h.run_steps(2);
    let lines = sftp_tab(h).log.len();
    click_button(h, "Download");
    let tab = sftp_tab(h);
    let jobs = tab.queue.jobs();
    assert_eq!(jobs.len(), 120);
    assert!(jobs.iter().all(|job| job.state == JobState::Paused && job.local == tab.local_dir.join(job.remote.rsplit('/').next().unwrap())));
    assert!(jobs.windows(2).all(|pair| pair[0].remote > pair[1].remote), "in the order on screen");
    assert_eq!(tab.log.len(), lines + 1);
    assert!(tab.log[lines].ends_with("Queued download of 120 files."), "{}", tab.log[lines]);
}

#[test]
fn a_long_selection_is_queued_without_holding_up_the_window() {
    let mut c = connected(|_| {});
    let h = &mut c.harness;
    let folder = here(h);
    let gate = Arc::new(Mutex::new(()));
    let tab = sftp_tab(h);
    lock(&tab.shared).remote = Arc::new((0..10_000).map(|n| remote_file(&folder, &format!("{n:05}.txt"), 1)).collect());
    tab.enqueue_paused[1] = true;
    tab.mark_all(Side::Remote);
    tab.gate = Some(gate.clone());
    let closed = lock(&gate);
    tab.transfer_selected(Side::Remote);
    h.run_steps(3);
    assert!(sftp_tab(h).queue.jobs().is_empty(), "the names are still worked out");
    drop(closed);
    wait_for(h, "the batch", &|tab| logged(tab, "Queued download of 10 000 files.") == 1);
    assert_eq!(sftp_tab(h).queue.jobs().len(), 10_000);
}

#[cfg(windows)]
#[test]
fn two_names_that_are_one_for_windows_become_two_files_and_replace_nothing_unasked() {
    let mut c = connected(|_| {});
    let h = &mut c.harness;
    let folder = here(h);
    let tab = sftp_tab(h);
    lock(&tab.shared).remote = Arc::new(vec![remote_file(&folder, "Report.csv", 1), remote_file(&folder, "report.csv", 2)]);
    tab.enqueue_paused[1] = true;
    tab.if_exists[1] = IfExists::Overwrite;
    // Only one of them is chosen, but the other one counts too.
    tab.panes[1].selected = Some("report.csv".into());
    tab.transfer_selected(Side::Remote);
    tab.panes[1].selected = Some("Report.csv".into());
    tab.transfer_selected(Side::Remote);
    let jobs = tab.queue.jobs();
    let names: HashSet<String> = jobs.iter().map(|job| job.destination_name().to_lowercase()).collect();
    assert_eq!((jobs.len(), names.len()), (2, 2), "{names:?}");
    let changed: Vec<IfExists> = jobs.iter().filter(|job| job.destination_name() != job.remote.rsplit('/').next().unwrap()).map(|job| job.if_exists).collect();
    assert_eq!(changed, [IfExists::Ask]);
}

#[test]
fn one_answer_is_enough_for_all_files_that_exist_already() {
    const FILES: usize = 12;
    for (button, mine, theirs, all) in [("Replace file", 0, FILES, FILES), ("Skip file", FILES, 0, FILES), ("Keep both", FILES, FILES, 2 * FILES)] {
        let mut c = connected(|root| for n in 0..FILES { std::fs::write(root.join(format!("{n:02}.txt")), b"theirs").unwrap(); });
        let local = c._dir.path().join("mine");
        std::fs::create_dir(&local).unwrap();
        for n in 0..FILES { std::fs::write(local.join(format!("{n:02}.txt")), b"mine").unwrap(); }
        let h = &mut c.harness;
        let tab = sftp_tab(h);
        tab.go_local(local.clone(), false);
        tab.mark_all(Side::Remote);
        tab.transfer_selected(Side::Remote);
        wait_for(h, "the question", &|tab| tab.open_conflict().is_some());
        h.get_by_label(&format!("Do the same for the other {} files", FILES - 1)).click();
        h.run_steps(2);
        click_button(h, button);
        wait_for(h, "all of them", &|tab| tab.queue.jobs().iter().all(|job| job.state == JobState::Done));
        assert!(h.query_by_label("File already exists").is_none());
        let files: Vec<Vec<u8>> = std::fs::read_dir(&local).unwrap().map(|entry| std::fs::read(entry.unwrap().path()).unwrap()).collect();
        let count = |content: &[u8]| files.iter().filter(|file| file.as_slice() == content).count();
        assert_eq!((count(b"mine"), count(b"theirs"), files.len()), (mine, theirs, all), "{button}");

        // The answer was about these files only.
        let tab = sftp_tab(h);
        tab.panes[1].selected = Some("00.txt".into());
        tab.panes[1].marked = Arc::default();
        tab.transfer_selected(Side::Remote);
        wait_for(h, "the next question", &|tab| tab.open_conflict().is_some());
        h.get_by_label("File already exists");
        h.get_by_label("This choice applies to this file only.");
    }
}

#[test]
fn the_question_about_an_existing_file_tells_which_one_is_newer() {
    let mut c = connected(|root| std::fs::write(root.join("notes.txt"), b"old text").unwrap());
    let source = c._dir.path().join("notes.txt");
    std::fs::write(&source, b"new").unwrap();
    let start = std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    for (path, minutes) in [(&source, 90), (&c.root.join("notes.txt"), 0)] {
        std::fs::File::options().write(true).open(path).unwrap().set_modified(start + Duration::from_secs(minutes * 60)).unwrap();
    }
    let h = &mut c.harness;
    let target = format!("{}/notes.txt", here(h));
    let tab = sftp_tab(h);
    tab.queue.enqueue(tab.session_id, Direction::Upload, source, target, IfExists::Ask, false);
    let (old, new) = (format!("8 B · {}", date_label(Some(1_700_000_000))), format!("3 B · {} · newer", date_label(Some(1_700_005_400))));
    for _ in 0..200 {
        h.run_steps(2);
        if h.query_by_label(&new).is_some() { break; }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(h.get_by_label(&new).rect().top() < h.get_by_label(&old).rect().top(), "the source stands above the destination");
}

/// Copies need their time.
fn over_a_slow_line() -> super::tests::Connected { connected_to(None, Some(20e6), |_| {}) }

/// A file that is long enough to look at its transfer.
fn big_download(c: &mut super::tests::Connected, name: &str) -> u64 {
    std::fs::File::create(c.root.join(name)).unwrap().set_len(400_000_000).unwrap();
    let local = c._dir.path().join(name);
    let h = &mut c.harness;
    let remote = format!("{}/{name}", here(h));
    let tab = sftp_tab(h);
    let id = tab.queue.enqueue(tab.session_id, Direction::Download, local, remote, IfExists::Overwrite, false);
    wait_for(h, "the start", &|tab| tab.queue.jobs().iter().any(|job| job.id == id && job.state == JobState::Running));
    id
}

#[test]
fn the_list_follows_the_running_transfer_until_the_person_looks_elsewhere() {
    let mut c = over_a_slow_line();
    let folder = here(&mut c.harness);
    let tab = sftp_tab(&mut c.harness);
    for n in 0..100 { tab.queue.enqueue(tab.session_id, Direction::Download, tab.local_dir.join(format!("{n}")), format!("{folder}/{n}"), IfExists::Ask, true); }
    let id = big_download(&mut c, "big.bin");
    let h = &mut c.harness;
    h.run_steps(3);
    let running = sftp_tab(h).transfers.offset;
    assert!(running > 1500.0 && sftp_tab(h).queue_sel == Some(id), "the running one is at the end: {running}");
    let above = h.get_by_label("Transfers").rect().center() + egui::vec2(300.0, 60.0);
    wheel(h, above, 700.0);
    let left = sftp_tab(h).transfers.offset;
    assert!(left < running - 300.0, "{left}");
    pass(h, 300);
    assert_eq!(sftp_tab(h).transfers.offset, left, "the list stays where the person looks");
    assert!(!sftp_tab(h).follow);
    click_button(h, "Follow");
    h.run_steps(3);
    assert_eq!(sftp_tab(h).transfers.offset, running);
    let _ = sftp_tab(h).queue.remove(id);
}

#[test]
fn the_running_transfer_stays_in_view_in_a_small_window() {
    let mut c = over_a_slow_line();
    c.harness.set_size(egui::vec2(733.0, 453.0));
    let folder = here(&mut c.harness);
    let tab = sftp_tab(&mut c.harness);
    for n in 0..30 { tab.queue.enqueue(tab.session_id, Direction::Download, tab.local_dir.join(format!("{n}")), format!("{folder}/{n}"), IfExists::Ask, true); }
    let id = big_download(&mut c, "big.bin");
    let h = &mut c.harness;
    let in_view = |h: &Harness, when: &str| {
        let row = h.query_by_label("Transferring").unwrap_or_else(|| panic!("the row is not there {when}")).rect();
        let head = h.get_by_label("Status").rect();
        assert!(row.top() >= head.bottom() && row.bottom() <= 453.0, "{when}: {row:?} below {head:?}");
    };
    h.run_steps(4);
    // Time enough for speed and time left to appear.
    for _ in 0..25 { pass(h, 100); in_view(h, "while the figures change"); }
    h.set_size(egui::vec2(733.0, 420.0));
    h.run_steps(4);
    h.set_size(egui::vec2(640.0, 453.0));
    h.run_steps(4);
    in_view(h, "after the window was made narrower");
    assert!(sftp_tab(h).follow);
    let _ = sftp_tab(h).queue.remove(id);
}

#[test]
fn a_running_copy_tells_the_time_left_and_leaves_the_screen_in_peace() {
    let mut c = over_a_slow_line();
    let id = big_download(&mut c, "big.bin");
    let h = &mut c.harness;
    let mut button = None;
    let mut line = None;
    for _ in 0..40 {
        pass(h, 100);
        line = h.query_all_by(|node| node.value().is_some_and(|text| text.contains("/s · ") && text.ends_with(" left"))).next().and_then(|node| node.accesskit_node().value());
        let place = h.get_by_label("Pause all").rect();
        assert_eq!(*button.get_or_insert(place), place, "the figures move no button");
        if line.is_some() { break; }
    }
    let line = line.expect("speed and time left are told");
    let time = line.rsplit(" · ").next().and_then(|time| time.strip_suffix(" left")).unwrap().to_owned();
    h.get_by_label(&time);
    h.get_by_label("0 uploads · 1 downloads · 1 active");
    h.get_by_label("Left");
    // Also with a list on its way: nobody asks for the next frame at once.
    far_away(h, 1500);
    sftp_tab(h).refresh(Side::Remote);
    h.remove_cursor();
    pass(h, 300);
    assert!(loading(h));
    let delays: Vec<Duration> = (0..10).map(|_| { h.step(); h.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay }).collect();
    assert!(delays.iter().all(|delay| *delay >= Duration::from_millis(100)), "{delays:?}");
    let _ = sftp_tab(h).queue.remove(id);
}

#[test]
fn folder_and_columns_are_saved_a_second_after_the_last_change() {
    let mut c = connected(|_| {});
    let other = c._dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let h = &mut c.harness;
    let saved = |h: &mut Harness| sftp_tab(h).core.get_profile_preferences("props").unwrap().1.sftp;
    sftp_tab(h).go_local(other.clone(), true);
    pass(h, 500);
    assert_ne!(saved(h).local_directory, other.display().to_string());
    // A column is wider now, and the mouse button is still down.
    sftp_tab(h).file_column_widths[2] = 133;
    sftp_tab(h).display_changed();
    h.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(300.0, 400.0)));
    let button = |pressed| egui::Event::PointerButton { pos: egui::pos2(300.0, 400.0), button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    h.input_mut().events.push(button(true));
    pass(h, 1200);
    assert_ne!(saved(h).local_directory, other.display().to_string(), "not in the middle of a movement");
    h.input_mut().events.push(button(false));
    pass(h, 200);
    assert_eq!(saved(h).local_directory, other.display().to_string());
}

#[test]
fn the_log_draws_only_the_lines_on_screen() {
    let mut c = connected(|_| {});
    let h = &mut c.harness;
    let tab = sftp_tab(h);
    tab.log = (0..2000).map(|n| format!("line {n:04}")).collect();
    tab.view = View::Log;
    h.run_steps(3);
    let lines = visible(h, "line ");
    assert!((10..100).contains(&lines.len()), "{}", lines.len());
    assert_eq!(lines.last().unwrap().0, "line 1999", "the newest one is in view");
    h.get_by_label("Copy the log").click();
    h.step();
    let copied = h.output().platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(text) if text.lines().count() == 2000));
    assert!(copied, "all lines can still be taken out");
}

#[test]
fn a_home_folder_is_never_uploaded_even_if_start_is_clicked_at_once() {
    let mut c = connected(|_| {});
    let h = &mut c.harness;
    let server = here(h);
    let home = platform::dirs::home().unwrap().display().to_string();
    sftp_tab(h).start_sync(&home, &server, "*.bak");
    wait_for(h, "the reason", &|tab| logged(tab, "Choose the folder of one project.") == 1);
    let tab = sftp_tab(h);
    assert!(tab.sync.is_none());
    assert!(matches!(&tab.dialog, Some(Dialog::Sync { local, remote, skip }) if *local == home && *remote == server && skip == "*.bak"), "the question is back with what was typed");
}

#[test]
fn windows_of_the_same_profile_can_save_their_columns_at_the_same_time() {
    let mut c = connected(|_| {});
    let core = sftp_tab(&mut c.harness).core.clone();
    let saved: Vec<bool> = std::thread::scope(|scope| {
        let windows: Vec<_> = (0..6u16).map(|n| { let core = &core; scope.spawn(move || super::actions::save_display(core, "props", &(format!("folder {n}"), [100 + n; 8]))) }).collect();
        windows.into_iter().map(|window| window.join().unwrap()).collect()
    });
    assert_eq!(saved, [true; 6]);
    let last = core.get_profile_preferences("props").unwrap().1.sftp;
    let n = last.file_column_widths[0] - 100;
    assert_eq!((last.local_directory, last.file_column_widths), (format!("folder {n}"), [100 + n; 8]), "folder and columns are of one window");
}

fn ask_to_delete(h: &mut Harness, name: &str) {
    let tab = sftp_tab(h);
    tab.panes[1].selected = Some(name.into());
    let rows = tab.selected_rows(Side::Remote);
    assert_eq!(rows.len(), 1);
    tab.dialog = Some(Dialog::Delete(delete::Deletion::new(tab, Side::Remote, rows)));
    wait_for(h, "the count", &|tab| matches!(&tab.dialog, Some(Dialog::Delete(deletion)) if deletion.question().1.is_none()));
    h.run_steps(2);
}

#[test]
fn folders_in_folders_are_counted_and_deleted_together() {
    let mut c = connected(|root| for n in 0..12 {
        let folder = root.join(format!("tree/{n}/inner/deep"));
        std::fs::create_dir_all(&folder).unwrap();
        for file in ["a.txt", "../b.txt", "../../c.txt"] { std::fs::write(folder.join(file), b"x").unwrap(); }
    });
    let root = c.root.clone();
    let h = &mut c.harness;
    ask_to_delete(h, "tree");
    h.get_by_label_contains("with everything in it? 36 files, 37 folders, 36 B.");
    click_button(h, "Delete");
    wait_for(h, "the folder to go", &|tab| !lock(&tab.shared).loading && !remote_listed(tab, "tree"));
    assert!(!root.join("tree").exists());
    assert_eq!(logged(sftp_tab(h), "Deleting 73 items…"), 1);
}

#[cfg(windows)]
#[test]
fn deleting_a_folder_spares_what_is_behind_a_junction_in_it() {
    let mut c = connected(|root| {
        for folder in ["tree/real/deep", "tree/empty", "outside/theirs"] { std::fs::create_dir_all(root.join(folder)).unwrap(); }
        for file in ["tree/real/a.txt", "outside/keep.txt", "outside/theirs/keep.txt"] { std::fs::write(root.join(file), b"x").unwrap(); }
        crate::junctions::tests::junction(&root.join("tree/real/link"), &root.join("outside"));
        std::os::windows::fs::symlink_dir(root.join("outside"), root.join("tree/link")).unwrap();
    });
    let root = c.root.clone();
    let h = &mut c.harness;
    ask_to_delete(h, "tree");
    click_button(h, "Delete");
    wait_for(h, "the folder to go", &|tab| !lock(&tab.shared).loading && !remote_listed(tab, "tree"));
    assert!(!root.join("tree").exists());
    for file in ["outside/keep.txt", "outside/theirs/keep.txt"] { assert!(root.join(file).exists(), "{file}"); }
}

#[test]
fn deleting_can_be_stopped_and_tells_how_much_is_gone() {
    const FILES: usize = 3000;
    let mut c = connected(|root| {
        std::fs::create_dir(root.join("many")).unwrap();
        for n in 0..FILES { std::fs::write(root.join(format!("many/{n}.txt")), b"x").unwrap(); }
    });
    let root = c.root.clone();
    let h = &mut c.harness;
    ask_to_delete(h, "many");
    let Some(Dialog::Delete(deletion)) = sftp_tab(h).dialog.take() else { panic!("no question") };
    let tab = sftp_tab(h);
    tab.delete_now(&deletion);
    let work = lock(&tab.shared).works.last().and_then(std::sync::Weak::upgrade).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while work.done() == 0 { assert!(Instant::now() < end); std::thread::yield_now(); }
    work.stop();
    drop(work);
    wait_for(h, "the answer", &|tab| lock(&tab.shared).error.is_some());
    let left = std::fs::read_dir(root.join("many")).unwrap().count();
    assert!(left > 0 && left < FILES, "{left}");
    let error = lock(&sftp_tab(h).shared).error.clone().unwrap();
    let expected = format!("Deleting was stopped: {} of 3 001 items are gone.", group_digits((FILES - left) as u64));
    assert!(error.contains(&expected), "{error}\n{expected}");
}

#[test]
fn long_work_is_shown_above_the_panes_until_it_ends() {
    let mut c = connected(|_| {});
    let h = &mut c.harness;
    let work = sftp_tab(h).show_work(background::Progress::new("Deleting", 10_000));
    work.add(1240);
    h.run_steps(2);
    assert!(h.query_by_label_contains("Deleting: ").is_none(), "short work does not move the panes");
    pass(h, 600);
    h.get_by_label("Deleting: 1 240 of 10 000");
    click_button(h, "Stop");
    assert!(work.stopped());
    h.get_by_label("Deleting: stopping…");
    drop(work);
    h.run_steps(2);
    assert!(h.query_by_label_contains("Deleting: ").is_none());
}

#[test]
fn rights_of_several_files_are_those_in_the_list_without_asking_for_each() {
    let mut c = connected(|_| {});
    let h = &mut c.harness;
    let folder = here(h);
    let with = |name: &str, mode: u32| { let mut file = remote_file(&folder, name, 1); file.stat.permissions = Some(0o100000 | mode); file };
    let tab = sftp_tab(h);
    // The server does not have these files, so it could not even answer.
    lock(&tab.shared).remote = Arc::new(vec![with("a.sh", 0o740), with("b.sh", 0o640)]);
    tab.mark_all(Side::Remote);
    let rows = tab.selected_rows(Side::Remote);
    tab.permissions_dialog(Side::Remote, rows);
    h.run_steps(2);
    let ticked = |name: &str| h.get_by_role_and_label(egui::accesskit::Role::CheckBox, name).accesskit_node().toggled() == Some(egui::accesskit::Toggled::True);
    assert_eq!(["Owner read", "Group read", "Owner execute", "Others read"].map(ticked), [true, true, false, false], "a right counts when both files have it");
}

/// Run it with optimisation to see what a person gets. Drawing by the graphics card comes on top.
#[test]
#[ignore = "measures the time of a frame"]
fn frame_time_with_fifty_thousand_files() {
    fn measure(h: &mut Harness, what: &str) {
        h.run_steps(5);
        let mut times: Vec<Duration> = (0..200).map(|_| { let start = Instant::now(); h.step(); start.elapsed() }).collect();
        times.sort_unstable();
        eprintln!("{what}: half of the frames within {:?}, 95 of 100 within {:?}, the slowest {:?}", times[100], times[190], times[199]);
    }
    let mut c = connected(|_| {});
    let folder = here(&mut c.harness);
    let remote: Vec<RemoteEntry> = (0..50_000).map(|n| remote_file(&folder, &format!("{} {:06}.jpg", if n % 2 == 0 { "Photo" } else { "photo" }, n * 7919 % 50_000), n * 17 % 90_000)).collect();
    let local: Vec<LocalEntry> = remote.iter().map(|e| LocalEntry { name: e.name.clone(), path: Path::new("here").join(&e.name), is_dir: false, size: e.stat.size, modified: Some(1_700_000_000) }).collect();
    let tab = sftp_tab(&mut c.harness);
    // As in the program itself, no frame waits for another thread.
    tab.gate = Some(Arc::default());
    tab.local = Arc::new(local);
    lock(&tab.shared).remote = Arc::new(remote);
    for side in [Side::Local, Side::Remote] { tab.settle(side); }
    measure(&mut c.harness, "nothing chosen");
    let tab = sftp_tab(&mut c.harness);
    for side in [Side::Local, Side::Remote] { tab.panes[side.index()].selected = Some("photo 000042.jpg".into()); }
    measure(&mut c.harness, "one chosen on each side");
    let tab = sftp_tab(&mut c.harness);
    tab.compare = true;
    for side in [Side::Local, Side::Remote] { tab.mark_all(side); }
    wait_for(&mut c.harness, "the comparison", &|tab| tab.comparison().is_some());
    measure(&mut c.harness, "all chosen and compared");
    let copies = ["one.bin", "two.bin"].map(|name| big_download(&mut c, name));
    measure(&mut c.harness, "the same with two transfers running");
    assert_eq!(sftp_tab(&mut c.harness).transfers.jobs.iter().filter(|job| job.state == JobState::Running).count(), 2);
    // What of that is the list of transfers, and what is the copying next to it?
    sftp_tab(&mut c.harness).queue.pause_ids(&copies);
    wait_for(&mut c.harness, "the pause", &|tab| tab.transfers.jobs.iter().all(|job| job.state == JobState::Paused));
    pass(&mut c.harness, 500);
    measure(&mut c.harness, "the same with both paused");
    let tab = sftp_tab(&mut c.harness);
    tab.compare = false;
    (tab.local, lock(&tab.shared).remote) = Default::default();
    measure(&mut c.harness, "empty folders with both paused");
    sftp_tab(&mut c.harness).queue.start_ids(&copies);
    wait_for(&mut c.harness, "the copying", &|tab| tab.transfers.jobs.iter().all(|job| job.state == JobState::Running));
    measure(&mut c.harness, "empty folders with both running");
    sftp_tab(&mut c.harness).queue.remove_ids(&copies);
    pass(&mut c.harness, 500);
    measure(&mut c.harness, "empty folders");
}
