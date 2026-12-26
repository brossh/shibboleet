use crate::i18n::tr;
use eframe::egui;


const HELP_ID: &str = "brossh-help-open";



pub fn link(ui: &mut egui::Ui) {
    if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::HELP, tr("Help"))), "help.link.help").clicked() {
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique(HELP_ID), true));
    }
}


pub fn render(ctx: &egui::Context) {
    let open = ctx
        .data(|d| d.get_temp::<bool>(egui::Id::unique(HELP_ID)).unwrap_or(false));
    if !open {
        return;
    }
    let mut open = true;
    let win = crate::dialogs::Dialog::new(tr("Shibboleet — Help"))
        .open(&mut open)
        
        .resizable(true)
        .default_width(560.0)
        
        ;
    win.show(ctx, |ui| {
        section(ui, tr("Getting started"), &[
            tr("A host you save becomes a profile in the left column. Press New, enter the address and the login, choose what is on the server, then press Save and connect. Save stores it without connecting."),
            tr("Double-click a profile row to connect instantly."),
            tr("Use the search box and the filters (Failed / Connected / Favourites) to narrow the list."),
        ]);
        section(ui, tr("Profiles"), &[
            tr("Profiles are stored in the app vault. You can also export a profile to an encrypted .vssh file and import it on another machine, or scan a folder for profiles."),
            tr("Click the star at the end of a row to favourite it. Right-click a row to reorder (Move up / down), reveal the profile file on disk, or edit / duplicate / delete."),
            tr("The small file glyph next to the star means the profile is linked to a .vssh file on disk."),
        ]);
        section(ui, tr("File manager"), &[
            tr("The SFTP file manager shows the local folder on the left and the remote folder on the right."),
            tr("Cut / Copy / Paste are in the menus of both panes. Ctrl+C / Ctrl+V also work on the remote files."),
            tr("Use Open with… to hand a local file to your desktop's default or chosen application."),
            tr("From server to server: click Local files above the left list and choose another server, or Other server… for FTPS, WebDAV or a Windows share. This works in the file window of every kind of server. The files of the other server take the place of this computer, and what you drag or copy goes from one server to the other. A server that is not connected is connected then. The data passes through the memory of this computer and is not stored here; neither server gets the password or key of the other."),
            tr("Login shows everything a server offers: SSH, RDP, VNC, FTPS, WebDAV, SMB, WinRM, Telnet and Serial. WinRM is PowerShell on a Windows computer: the commands run there. The server needs Enable-PSRemoting once, as administrator. Each has a line with a button to open it. The arrow at the end of the line shows its settings and the button to remove it. Every line has its own user and password. Add as many as you need, also several of a kind: SSH for admin and for root, RDP for each person. The buttons under the lines do that. The first service of a kind takes over the login of SSH until you type another user or password; the button with the arrow takes that back. An empty address means the server itself. Port, two-factor codes, proxy and port knocking are in the settings of the SSH line. The other pages, such as Options and Terminal, are the same for all logins of a server. Changes and removals take effect when you press Save; Discard takes them back."),
            tr("Servers without SSH: tick Save this server in Tools, Open remote filesystem… or under Other server…, and an FTPS, WebDAV or Windows share address stays in the encrypted vault with its password. It is then in the list below the profiles and in the menu of the left panel, and one click opens it. Right-click it in the list to change or delete it. Unfinished transfers of a saved server wait until it is opened again, also after a restart."),
            tr("Select several rows with Ctrl or Shift and drag. Delete also removes full folders, after showing what is inside. Local files go to the Recycle Bin, files on the server are gone."),
            tr("A folder is counted before it is copied: you see its size and the free space, and nothing is copied when there is not enough. Names that Windows cannot store, such as api:01.log, are changed, and a link next to the transfer shows the list."),
            tr("Transfers wait in a queue; several run at the same time (Settings, General). A dropped connection is retried. When a file exists already you decide for one file or for all."),
            tr("Line endings: scripts saved by Windows programs get Linux line endings on upload, so /bin/bash^M does not happen. Your own file stays as it is. Off in Settings, General. For a file on the server: right-click, Convert to Linux line endings. Uploads to SMB shares are not changed."),
            tr("Open SFTP as administrator (right-click a server) opens the files with root rights through sudo."),
            tr("Follow the terminal: the button above the lists keeps the remote folder the same as in the terminal. In the terminal: right-click, Show this folder in the file window."),
            tr("Windows drive: right-click a folder, Connect as a Windows drive. To have it after each login, tick it on the Files page of the server. Explorer opens files up to about 50 MB there."),
            tr("End of a large file: right-click a big log to download only its last part."),
        ]);
        section(ui, tr("Less to worry about"), &[
            tr("Protected server: right-click a profile and tick it. The server gets a red mark everywhere, and a dangerous command typed at its prompt waits until you confirm it. The check knows common shell prompts; it cannot see into other programs."),
            tr("Run on several servers (Tools menu): one command, the answers side by side. Failures come first, equal answers are shown once."),
            tr("Upload changes automatically (Local menu of the file manager): files you save in a project folder go to the server while the tab is open. Nothing is deleted there, and a file somebody else changed is not replaced without asking."),
            tr("Earlier versions (right-click a remote file you edit): every saved state until you log out, with the difference and a way back."),
            tr("The system monitor starts with what needs attention: full disks, failed services, memory, load, the clock."),
            tr("After a reconnect a new shell returns to the folder where you were."),
            tr("Import servers (Tools menu) brings in servers from 19 programs, among them PuTTY, WinSCP, MobaXterm, Termius, Xshell and the OpenSSH config, and from CSV tables. Passwords that can be read come along into the encrypted vault."),
            tr("Workspaces (Tools menu) save the open tabs with their panes and folders under a name and open them all again."),
        ]);
        section(ui, tr("Terminal panes"), &[
            tr("Scroll with the wheel, with Shift+PageUp and Shift+PageDown, or with the bar on the right: drag it, or click anywhere on it. While you read older lines, new output does not move them; To the end brings you back. The line spacing is in the terminal settings."),
            tr("Split right and Split down put several terminals in one tab. Drag the border between two panes to resize them; double-click it to make them equal."),
            tr("Drag a pane by its title to move it: the highlighted area shows where it will go. Near a side of another pane it takes that half, in the middle the two trade places."),
            tr("The outlined pane receives what you type. Everything else, such as Clear screen, is in the ... menu."),
            tr("Reconnect works in the same pane and keeps the output above the new shell."),
            tr("Prepare commands (right-click): write the next command while the current one runs, or paste a list and send it one by one."),
            tr("Use selected lines as arguments (right-click): every selected line is quoted for bash and put into a prepared command. Write the command in front of them."),
            tr("Find in all terminals (right-click): look for the selected text in the output of every open terminal. A click on a line leads to it. The servers are not asked."),
            tr("Show output without repeats (right-click) opens a copy of the output. Equal lines in a row become one with a count, and Hide lines like this puts away what you do not need. The terminal stays as it is."),
            tr("Way back: before a command that changes the firewall, the network or SSH, Shibboleet offers to save the settings on the server. The server then undoes the changes by itself after a few minutes, even if nobody can connect any more. Shibboleet tries a new connection meanwhile; click Keep changes when everything works. It needs a Linux server and root or sudo, a restart of the server ends it, and what you had written is kept in /root. Right-click, Open a way back, does the same before you start."),
            tr("Since your last visit: after a login one line says what changed on the server: disks, services, settings below /etc, ports, updates. No line means Shibboleet saw no change. The names and numbers it compares are kept in the vault, never the contents of files."),
            tr("Dotted words: rest the pointer on an address, a port or a process number to see which of your servers it is, what listens there or what the process is now. The server is asked only then."),
            tr("All three can be turned off in Settings, on the Terminal page, under Help at work."),
            tr("Snippets may have blanks: restart {{service}} asks for the service."),
            tr("Errors and warnings are shown in colour. Add your own words in Settings, Terminal defaults."),
            tr("Record sessions (terminal settings) writes the output to a file, with passwords and keys cut out where they can be recognised."),
        ]);
        section(ui, tr("Keyboard"), &[
            tr("The only shortcuts are copy and paste. In a terminal: Ctrl+Shift+C copies the selection, Ctrl+Shift+V or Shift+Insert pastes. In text fields and remote files: Ctrl+C / Ctrl+V."),
            tr("Every other key in a terminal goes to the remote side. Everything else in Shibboleet is in the buttons and right-click menus."),
        ]);
        section(ui, tr("Many servers"), &[
            tr("Same settings as another host (Options page): choose a host to follow and which settings. Change them there, and all followers change. A setting you change in a follower is its own from then on."),
            tr("Hosts on several computers (Tools menu): keep the hosts the same through a folder both computers can open. The files are encrypted with a password you choose. You see the differences first; nothing is deleted or overwritten without your choice."),
            tr("Listening ports in the system monitor show what a server offers. Forward opens the port on this computer."),
            tr("Remote desktop: add more computers behind one SSH server on the Desktop page."),
            tr("For a shortcut or a script: shibboleet --connect HOST, --files HOST, and shibboleet ctrl run HOST COMMAND. Right-click a server to copy the command. They need the running, unlocked program and follow the same rules as AI agents."),
        ]);
        section(ui, tr("Password for sudo"), &[
            tr("Save it on the Options page of a server; it is kept in the encrypted vault. When sudo asks in a terminal, a button offers to enter it. AI agents just write sudo, also in the middle of a longer command such as npm run build && sudo systemctl restart app. You decide about the whole command once; if it starts a script that calls sudo, the question lists these calls. Then only the sudo calls you saw run as root: the build gets neither the password nor a permission of sudo, and nothing stays open afterwards. What sudo starts for an agent does not get what you type in the terminal; the agent has to send an answer along."),
            tr("An account that somebody else controls can spy on every sudo password typed there, whatever program is used."),
        ]);
        section(ui, tr("Paired administration with MCP"), &[
            tr("What agents may do is set for each server (Options page): no access, watch only, read and diagnose, confirm every change, or work and ask about dangerous steps. In Settings, AI & MCP you can give each assistant its own token with its own servers, folders and time limit; the smaller limit counts."),
            tr("Passwords, keys and tokens in what agents read are replaced where they can be recognised, and files that hold secrets wait for you."),
            tr("Agent shell commands use the existing terminal for the SSH session. A new terminal opens only when none is available; commands run one at a time and preserve the shell's directory and variables."),
            tr("Use for agent selects the terminal for subsequent commands. Switching tabs does not change this selection. Commands and output appear live in that terminal."),
            tr("Pause agents, at the bottom of the main window, interrupts their terminal work, cancels queued commands and pauses new agent actions. Resume agents is available only in the GUI. Completed changes are not undone."),
            tr("The Agent activity panel (Agents, at the bottom of the main window) lists what agents do while they do it. Click a line for its reason, result and difference. From there you can stop an action, undo a file change or go to the place."),
            tr("Commands that only look, or write only to temporary folders and to folders you opened, run at once. Programs and scripts Shibboleet does not know, writes elsewhere, dangerous commands, deletions, uploads and changes with root rights wait for your decision. Shibboleet reads an unknown script before it runs. You can allow one program, or one script while its contents stay the same, until the session ends. The check is a help, not a guarantee."),
            tr("Decide later keeps a request in the panel; nothing runs until you allow it. Your answer to a rejected request is sent to the agent."),
            tr("Allow further changes in a folder when an agent has a longer job there. Deleting, permissions and uploads still ask. The panel lists open folders and closes them with X; they also end with the session."),
            tr("Work journal: turn it on in Settings, AI & MCP. What agents do is then kept on this computer with the time, server, reason and result. Open it with Tools, Work journal, add your own notes and save a report. Typed text, contents of files and output of commands that worked are not saved; passwords and keys are cut out where they can be recognised."),
            tr("The file tab opens the folder where the agent works. Go to another folder to stay there; Follow agent goes back to it."),
        ]);
        section(ui, tr("Host keys"), &[
            tr("On first connection a server's host key is trusted automatically (trust-on-first-use)."),
            tr("If a known key changes, the GUI asks for confirmation before re-trusting it."),
        ]);
        section(ui, tr("Settings"), &[
            tr("The vault locks itself after the time you choose on the General page, and when Windows is locked. Open sessions go on."),
            tr("Grouping, sorting and density of the profile list are in Settings, on the Profile list page."),
            tr("Per-profile connection details (algorithms, timeouts, forwarding, keep-alive) live in each profile's tabs under the connection form."),
        ]);
        crate::dialogs::footer(ui, |ui| { if crate::automation::named(ui.add(crate::dialogs::secondary(tr("Close"))), "help.render.close").clicked() { ui.close_kind(egui::UiKind::Window); } });
    });
    if !open {
        ctx.data_mut(|d| d.remove::<bool>(egui::Id::unique(HELP_ID)));
    }
}

fn section(ui: &mut egui::Ui, title: &str, lines: &[&str]) {
    ui.add_space(6.0);
    ui.label(egui::RichText::new(title).strong().size(15.0));
    ui.add_space(2.0);
    for line in lines {
        ui.label(egui::RichText::new(*line).color(ui.visuals().weak_text_color()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn the_paragraphs_stand_below_each_other_in_a_small_window() {
        for language in ["en", "ru"] {
            crate::i18n::set_language(language);
            let mut h = Harness::builder().with_size([700.0, 500.0]).build_ui(|ui| {
                crate::theme::install_fonts(ui.ctx());
                link(ui);
                render(ui.ctx());
            });
            h.get_by_label(tr("Help")).click(); h.run();
            // Of the first paragraph to the last heading, all in one column.
            let left = h.get_by_label(tr("Getting started")).rect().left();
            let mut texts: Vec<_> = h.get_all_by_role(egui::accesskit::Role::Label).map(|n| n.rect())
                .filter(|r| (r.left() - left).abs() < 1.0 && r.height() > 1.0).collect();
            texts.sort_by(|a, b| a.top().total_cmp(&b.top()));
            assert!(texts.len() > 60, "{language}: {}", texts.len());
            for pair in texts.windows(2) { assert!(pair[1].top() >= pair[0].bottom() - 0.5, "{language}: {pair:?}"); }
        }
        crate::i18n::set_language("en");
    }

    #[test]
    fn help_opens_from_the_link_and_closes_from_the_header() {
        let mut h = Harness::builder().with_size([900.0, 700.0]).build_ui(|ui| {
            crate::theme::install_fonts(ui.ctx());
            link(ui);
            render(ui.ctx());
        });
        h.get_by_label("Help").click(); h.run();
        h.get_by_role_and_label(egui::accesskit::Role::Window, "Shibboleet — Help");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Close dialog").click(); h.run();
        assert!(h.query_by_label("Shibboleet — Help").is_none());
    }
}
