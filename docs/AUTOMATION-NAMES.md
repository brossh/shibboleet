# Names of the controls

Made by `automation/autoit/names.py`, do not edit by hand. The rules are in
[AUTOMATION.md](AUTOMATION.md). `KEY` is a key of this run of the program, `N` and
other capitals stand for a number or a word. Inside a file window or a terminal the
name follows `session.S.files.P.` or `session.S.terminal.P.`; a service of the login
page follows `login.service.KEY.KIND.`, and SSH there follows `login.ssh.`.

## about_tab.rs

- `about.release_notes`
- `about.resources`
- `about.updates`
- `about_tab.download_and_verify`
- `about_tab.make_shibboleet_the_default_for_vssh_files`

## app/agents.rs

- `agents.clear`
- `agents.downloads`
- `agents.earlier`
- `agents.folder.KEY`
- `agents.journal`
- `agents.list`
- `agents.panel`
- `agents.program.KEY`
- `agents.resize`
- `agents.step.N.copy`
- `agents.step.N.expand`
- `agents.step.N.review`
- `agents.step.N.row`
- `agents.step.N.show`
- `agents.step.N.stop`
- `agents.step.N.undo`
- `app.agents.agent_menu.hide_reading`
- `app.agents.agent_menu.save_to_a_file`
- `app.agents.agent_menu.settings`
- `app.agents.agent_panel_body.close_the_agent_panel`
- `menu.agent_menu.more_about_agent_activity`
- `review.allow`
- `review.answer`
- `review.detail`
- `review.folder`
- `review.hidden.N`
- `review.later`
- `review.next`
- `review.previous`
- `review.program`
- `review.reject`
- `review.text`

## app/dialogs.rs

- `auth.cancel`
- `auth.challenge.I`
- `auth.change`
- `auth.password`
- `auth.submit`
- `auth.username`
- `banner.body`
- `banner.ok`
- `banner.text`
- `dialog.auth.method`
- `dialog.clipboard_window.close`
- `dialog.host_key_dialog.accept_new_key_and_connect`
- `dialog.host_key_dialog.cancel`
- `dialog.profile_dialog.cancel`
- `dialog.profile_dialog.close`
- `dialog.profile_dialog.import`
- `dialog.profile_dialog.import_name`
- `dialog.saved_server_delete_ui.cancel`
- `dialog.saved_server_delete_ui.delete`
- `dialog.serial_dialog_ui.cancel`
- `dialog.serial_dialog_ui.config`
- `dialog.serial_dialog_ui.connect`
- `dialog.serial_dialog_ui.path`
- `dialog.telnet_dialog_ui.cancel`
- `dialog.telnet_dialog_ui.connect`
- `dialog.telnet_dialog_ui.host`
- `dialog.telnet_dialog_ui.port`
- `host_key.NAME`
- `host_key.cancel`
- `host_key.known`
- `host_key.once`
- `host_key.presented`
- `host_key.save`
- `key_login.cancel`
- `key_login.password`
- `key_login.unlock`
- `menu.serial_dialog_ui.devices`
- `notification.KEY.close`
- `notification.KEY.dismiss`
- `notification.KEY.text`
- `profile_bundle.body`
- `saved_server.KEY`
- `saved_server.delete`
- `saved_server.edit`
- `saved_server.open`
- `serial.port.KEY`

## app/find_all.rs

- `app.find_all.find_all_window.case_sensitive`
- `app.find_all.find_all_window.close`
- `app.find_all.find_all_window.find`
- `find_all.list`
- `find_all.match.KEY`
- `find_all.query`
- `find_all.terminal.KEY`

## app/import.rs

- `app.import.server_import_window.all`
- `app.import.server_import_window.cancel`
- `import.file.SOURCE`
- `import.folder.SOURCE`
- `import.item.KEY`
- `import.list`
- `import.none`
- `import.password`
- `import.sources`
- `import.submit`
- `import.unlock`
- `import.with_passwords`
- `menu.server_import_window.from_a_file`

## app/journal.rs

- `app.journal.journal_contents.add_note`
- `app.journal.journal_contents.delete_journal`
- `app.journal.journal_contents.note`
- `app.journal.journal_contents.problems`
- `app.journal.journal_contents.save_report`
- `app.journal.journal_contents.save_table`
- `app.journal.journal_contents.turn_on`
- `app.journal.journal_contents.words`
- `journal.details`
- `journal.item.KEY`
- `journal.list`
- `journal.period.PERIOD`
- `journal.server`
- `journal.server.KEY`
- `journal.servers.all`

## app/menus.rs

- `app.menus.park_list.clear_filters`
- `app.menus.park_list.clear_search_and_filters`
- `app.menus.park_list.connect_selected`
- `app.menus.park_list.copy_command_for_a_shortcut`
- `app.menus.park_list.copy_connection_string`
- `app.menus.park_list.delete_profile`
- `app.menus.park_list.delete_selected`
- `app.menus.park_list.disconnect`
- `app.menus.park_list.disconnect_selected`
- `app.menus.park_list.edit_profile`
- `app.menus.park_list.export_selected`
- `app.menus.park_list.import_profiles`
- `app.menus.park_list.move_down`
- `app.menus.park_list.move_up`
- `app.menus.park_list.rename_profile`
- `app.menus.park_list.reveal_profile_file`
- `app.menus.park_list.save_host_as_profile`
- `app.menus.park_list.save_tag`
- `app.menus.park_list.select_all_matching`
- `header.profile`
- `header.tools`
- `menu.about_shibboleet`
- `menu.clipboard_history`
- `menu.exit_shibboleet`
- `menu.import_servers`
- `menu.journal`
- `menu.load_profile`
- `menu.network_scanner`
- `menu.new_profile`
- `menu.open_remote_filesystem`
- `menu.park_list.edit_tag`
- `menu.park_list.open_with`
- `menu.park_list.organize`
- `menu.profile_bundles`
- `menu.profile_view_menus.recent_profile_files`
- `menu.reset_profile`
- `menu.run_many`
- `menu.save_profile_as`
- `menu.scan_folder_for_profiles`
- `menu.serial_connection`
- `menu.sync`
- `menu.telnet_connection`
- `menu.workspaces`
- `profile.connect_on_startup`
- `profile.protected`
- `profiles.context.KIND`
- `profiles.context.connect`
- `profiles.context.login.KEY`
- `profiles.context.new`
- `profiles.context.rdp.KEY`
- `profiles.context.service.KIND`
- `profiles.favourite.KEY`
- `profiles.filter`
- `profiles.filter.clear_connected`
- `profiles.filter.clear_failed`
- `profiles.filter.clear_favourites`
- `profiles.filter.connected`
- `profiles.filter.failed`
- `profiles.filter.favourites`
- `profiles.group.KEY`
- `profiles.import`
- `profiles.item.KEY`
- `profiles.list`
- `profiles.new`
- `profiles.open.KIND`
- `profiles.recent.KEY`
- `profiles.run_many`
- `profiles.search`
- `profiles.selected`
- `profiles.tag`

## app/run_many.rs

- `app.run_many.answers.copy_all_answers`
- `app.run_many.confirm_run_many.do_not_run`
- `app.run_many.confirm_run_many.run_everywhere`
- `app.run_many.run_many_window.all_connected`
- `app.run_many.run_many_window.command`
- `app.run_many.run_many_window.connect_them`
- `app.run_many.run_many_window.seconds`
- `app.run_many.run_many_window.stop`
- `run_many.answer.KEY.choose`
- `run_many.answer.KEY.servers.STATE`
- `run_many.answer.KEY.text`
- `run_many.answers`
- `run_many.clear`
- `run_many.confirm`
- `run_many.differences`
- `run_many.line.KEY.choose`
- `run_many.state`
- `run_many.submit`
- `run_many.target.KEY`
- `run_many.targets`

## app/status.rs

- `app.status.log_preview.log_filter_text`
- `log.entry.N.LEVEL`
- `log.errors`
- `log.info`
- `log.last`
- `log.list`
- `log.warnings`

## app/sync.rs

- `app.sync.sync_window.choose`
- `app.sync.sync_window.close`
- `app.sync.sync_window.compare`
- `app.sync.sync_window.folder`
- `sync.item.KEY.CHOICE`
- `sync.item.KEY.action`
- `sync.keep.KEY`
- `sync.list`
- `sync.password`
- `sync.repeat`
- `sync.stop`
- `sync.submit`

## app/tabs.rs

- `editor.body`
- `status.log.resize`
- `tabs.N`
- `tunnels.remote`

## app/workplaces.rs

- `app.workplaces.workplaces_window.close`
- `app.workplaces.workplaces_window.delete_workspace`
- `app.workplaces.workplaces_window.keep`
- `app.workplaces.workplaces_window.name`
- `app.workplaces.workplaces_window.save_workspace`
- `workspaces.delete.KEY`
- `workspaces.list`
- `workspaces.name.KEY`
- `workspaces.open.KEY`
- `workspaces.update.KEY`

## app/workspace.rs

- `session.ID.close`
- `session.ID.tab`
- `workspace.context.close`
- `workspace.context.detach`
- `workspace.context.disconnect`
- `workspace.editor`
- `workspace.focus`
- `workspace.menu.editor`
- `workspace.menu.list`
- `workspace.menu.tab.N`
- `workspace.tabs`
- `workspace.tabs_bar`

## app.rs

- `app.dirty_close_window.discard_changes`
- `app.dirty_close_window.keep_editing`
- `app.dirty_close_window.save_and_close`
- `app.profile_action_dialogs.delete`
- `app.profile_action_dialogs.rename`
- `header.settings`
- `login.cancel`
- `login.connect`
- `login.discard`
- `login.save`
- `login.state`
- `logout.cancel`
- `logout.list`
- `logout.submit`
- `profile_action.cancel`
- `profile_action.name`
- `profiles.delete.cancel`
- `profiles.resize`
- `status.connection`
- `status.log_out`
- `status.mcp`
- `vault.confirm`
- `vault.exit`
- `vault.password`
- `vault.unlock`

## assistants_ui.rs

- `assistant.access`
- `assistant.duration`
- `assistant.duration.N`
- `assistant.duration.keep`
- `assistant.server.KEY`
- `assistant.servers.all`
- `assistant.servers.list`
- `assistant.servers.only`
- `assistant.submit`
- `assistant.token.copy`
- `assistants_ui.add_assistant`
- `assistants_ui.copy_configuration`
- `assistants_ui.discard`
- `assistants_ui.folders`
- `assistants_ui.i_have_copied_it`
- `assistants_ui.keep_assistant`
- `assistants_ui.name`
- `assistants_ui.remove_assistant`

## clipboard_history.rs

- `clipboard.entry.N.copy`
- `clipboard.entry.N.forget`
- `clipboard.entry.N.save_as_slot`
- `clipboard.list`
- `clipboard.slot.KEY.copy`
- `clipboard.slot.KEY.delete`
- `clipboard.slot.name`
- `clipboard.slot.save`
- `clipboard_history.history_window.cancel`
- `clipboard_history.history_window.clear_history`
- `clipboard_history.history_window.filter`
- `clipboard_history.history_window.masked`
- `clipboard_history.history_window.paused`

## command_palette.rs

- `command_palette.query`
- `palette.command.ACTION`
- `palette.hit.KEY`
- `palette.list`
- `palette.session.KEY`

## command_steps.rs

- `command_steps.bar.close_prepared_commands`
- `command_steps.bar.run`
- `command_steps.bar.skip`
- `command_steps.list`
- `command_steps.text`
- `snippet.value.N`

## dialogs.rs

- `dialog.N`
- `dialogs.confirm.action`
- `dialogs.confirm.cancel`

## file_pick.rs

- `file_pick.NAME.browse`
- `file_pick.NAME.path`
- `file_pick.NAME.submit`
- `file_pick.all_files`
- `file_pick.back`
- `file_pick.cancel`
- `file_pick.drive.KEY`
- `file_pick.go`
- `file_pick.hidden`
- `file_pick.home`
- `file_pick.item.KEY`
- `file_pick.list`
- `file_pick.location`
- `file_pick.name`
- `file_pick.refresh`
- `file_pick.replace_file`
- `file_pick.submit`
- `file_pick.up`
- `menu.ui.drives`

## follow_ui.rs

- `follow.GROUP`
- `options.follow`
- `template.item.KEY`
- `template.none`

## forward_tabs.rs

- `forward.ok`
- `forward_tabs.add`
- `forward_tabs.bind_address`
- `forward_tabs.bind_port`
- `forward_tabs.cancel`
- `forward_tabs.comment`
- `forward_tabs.connect_interface`
- `forward_tabs.edit`
- `forward_tabs.remove`
- `forward_tabs.target`
- `tunnels.list`
- `tunnels.rule.N`

## help.rs

- `help.link.help`
- `help.render.close`

## host_keys_ui.rs

- `host_keys.edit.cancel`
- `host_keys.export.all`
- `host_keys.export.cancel`
- `host_keys.export.path`
- `host_keys.host`
- `host_keys.import.cancel`
- `host_keys.import.path`
- `host_keys.item.KEY`
- `host_keys.list`
- `host_keys.remove.cancel`
- `host_keys_ui.close`
- `host_keys_ui.dialog_ui.apply`
- `host_keys_ui.dialog_ui.import_file`
- `host_keys_ui.dialog_ui.remove`
- `host_keys_ui.dialog_ui.write_export`
- `host_keys_ui.export`
- `host_keys_ui.import`
- `host_keys_ui.modify`
- `host_keys_ui.remove`

## keys_ui.rs

- `keys.algorithm`
- `keys.algorithm.I`
- `keys.bits.BITS`
- `keys.export.cancel`
- `keys.export.openssh`
- `keys.export.private`
- `keys.export.private_openssh`
- `keys.export.public`
- `keys.export.putty`
- `keys.export.ssh2`
- `keys.generate.cancel`
- `keys.generate.comment`
- `keys.generate.confirm`
- `keys.generate.password`
- `keys.import.cancel`
- `keys.import.name`
- `keys.import.password`
- `keys.import.path`
- `keys.item.KEY`
- `keys.list`
- `keys.password.cancel`
- `keys.password.confirm`
- `keys.password.current`
- `keys.password.new`
- `keys.password.save`
- `keys.remove.cancel`
- `keys.rename.cancel`
- `keys.rename.name`
- `keys.rename.save`
- `keys.save.cancel`
- `keys.save.confirm`
- `keys.save.password`
- `keys.save.path`
- `keys.save.submit`
- `keys.scope`
- `keys.size`
- `keys.slot`
- `keys.unlock.cancel`
- `keys.unlock.password`
- `keys_ui.buttons.export`
- `keys_ui.buttons.generate_key`
- `keys_ui.buttons.import`
- `keys_ui.buttons.modify`
- `keys_ui.buttons.remove`
- `keys_ui.buttons.unlock_key`
- `keys_ui.change_passphrase`
- `keys_ui.close`
- `keys_ui.dialog_ui.export`
- `keys_ui.dialog_ui.generate`
- `keys_ui.dialog_ui.import_file`
- `keys_ui.dialog_ui.legacy_binary_key_format`
- `keys_ui.dialog_ui.legacy_text_key_format`
- `keys_ui.dialog_ui.remove`
- `keys_ui.dialog_ui.unlock`
- `keys_ui.fact.N`
- `keys_ui.message`

## link.rs

- `link.address_row.connect`
- `link.page.host`
- `link.page.path`
- `link.page.port`
- `serial.baud`
- `serial.devices`

## live_numbers.rs

- `explain.open.KEY`

## login_tab.rs

- `login.address`
- `login.name`
- `login.paste.dismiss`
- `login.paste.open`
- `login.paste.undo`
- `login.ssh.auth`
- `login.ssh.auth.M`
- `login.ssh.certificate`
- `login.ssh.host_keys`
- `login.ssh.kbdi_fallback`
- `login.ssh.key`
- `login.ssh.key.KEY`
- `login.ssh.key.list`
- `login.ssh.keys`
- `login.ssh.knock`
- `login.ssh.knock.delay`
- `login.ssh.knock.ports`
- `login.ssh.network`
- `login.ssh.obfuscation`
- `login.ssh.obfuscation.keyword`
- `login.ssh.obfuscation.legacy`
- `login.ssh.obfuscation.none`
- `login.ssh.obfuscation.obfs4`
- `login.ssh.password`
- `login.ssh.port`
- `login.ssh.proxy`
- `login.ssh.show_password`
- `login.ssh.store_password`
- `login.ssh.totp.copy`
- `login.ssh.totp.secret`
- `login.ssh.totp.visibility`
- `login.ssh.transport`
- `login.ssh.two_factor`
- `login.ssh.user`
- `login.suggestion.KEY`

## mcp_ui.rs

- `mcp.body`
- `mcp.endpoint.copy`
- `mcp.example`
- `mcp.example.copy`
- `mcp.http`
- `mcp.keep`
- `mcp.network`
- `mcp.replace`
- `mcp.token.copy`
- `mcp.token.regenerate`
- `mcp.token.visibility`
- `mcp_ui.close`
- `mcp_ui.contents.address`
- `mcp_ui.contents.allow_network_access`
- `mcp_ui.contents.cancel_network_access`

## netscan_tab.rs

- `menu.ui.export_scan_results`
- `netscan_tab.address`
- `netscan_tab.address_to`
- `netscan_tab.connection_prompt_ui.cancel`
- `netscan_tab.connection_prompt_ui.connect`
- `netscan_tab.connection_prompt_ui.username`
- `netscan_tab.credentials_ui.hide_admin`
- `netscan_tab.credentials_ui.load_vault_profiles`
- `netscan_tab.credentials_ui.only_shares`
- `netscan_tab.credentials_ui.search_shares`
- `netscan_tab.credentials_ui.username`
- `netscan_tab.credentials_ui.workgroup`
- `netscan_tab.filter`
- `netscan_tab.host_menu.PATH`
- `netscan_tab.host_menu.copy_selected_addresses`
- `netscan_tab.host_menu.open_smb_shares`
- `netscan_tab.host_menu.remove`
- `netscan_tab.host_menu.rescan`
- `netscan_tab.host_menu.wake_on_lan`
- `netscan_tab.host_ui.copy_path`
- `netscan_tab.host_ui.explore`
- `netscan_tab.host_ui.properties`
- `netscan_tab.options_page.allow_arp_outside_subnet`
- `netscan_tab.options_page.always_probe`
- `netscan_tab.options_page.attempts`
- `netscan_tab.options_page.descending`
- `netscan_tab.options_page.display_inactive`
- `netscan_tab.options_page.enumerate_folders`
- `netscan_tab.options_page.enumerate_other_shares`
- `netscan_tab.options_page.enumerate_printers`
- `netscan_tab.options_page.hide_admin_shares`
- `netscan_tab.options_page.max_in_flight`
- `netscan_tab.options_page.only_shares`
- `netscan_tab.options_page.port_timeout_ms`
- `netscan_tab.options_page.ports`
- `netscan_tab.options_page.resolve_mdns`
- `netscan_tab.options_page.resolve_names`
- `netscan_tab.options_page.resolve_netbios`
- `netscan_tab.options_page.resolve_vendor`
- `netscan_tab.options_page.scan_shares`
- `netscan_tab.options_page.timeout_ms`
- `netscan_tab.start`
- `scanner.column.N`
- `scanner.connect.credentials`
- `scanner.connect.manual`
- `scanner.connect.password`
- `scanner.connect.profile.KEY`
- `scanner.detect`
- `scanner.host.KEY.COLUMN`
- `scanner.host.KEY.expand`
- `scanner.list`
- `scanner.method.arp`
- `scanner.method.both`
- `scanner.method.icmp`
- `scanner.options`
- `scanner.preset.ports`
- `scanner.preset.quick`
- `scanner.preset.shares`
- `scanner.properties.close`
- `scanner.section.PAGE`
- `scanner.share.KEY`
- `scanner.share.disk_space`
- `scanner.share.map`
- `scanner.smb.credentials`
- `scanner.smb.manual`
- `scanner.smb.password`
- `scanner.smb.profile.KEY`
- `scanner.sort.N`
- `scanner.stop`
- `scanner.width`

## notes_tab.rs

- `notes_tab.notes`

## options_tab.rs

- `options.agent_access`
- `options.agents`
- `options.banner`
- `options.bind_address`
- `options.ipv6`
- `options.logout`
- `options.open_desktop`
- `options.open_sftp`
- `options.open_terminal`
- `options.reconnect`
- `options.reexecute`
- `options.retry_delay`
- `options.sudo_password`
- `options.terminate`
- `options_tab.forget`
- `options_tab.local_command`
- `options_tab.protected`

## output_highlight.rs

- `highlight.messages`
- `highlight.word.N.color`
- `highlight.word.N.remove`
- `highlight.word.N.text`
- `output_highlight.settings_ui.highlight_a_word`

## profile_ui.rs

- `profile_ui.confirm_password`
- `profile_ui.load.cancel`
- `profile_ui.load.load`
- `profile_ui.password`
- `profile_ui.save_as.cancel`
- `profile_ui.save_as.save`

## proxy_ui.rs

- `proxy.apply`
- `proxy.body`
- `proxy.global`
- `proxy.password`
- `proxy.port`
- `proxy.server`
- `proxy.type`
- `proxy.type.KIND`
- `proxy.use_profile_password`
- `proxy.username`
- `proxy_ui.cancel`
- `proxy_ui.fields.bypass`
- `proxy_ui.fields.jump_host`
- `proxy_ui.fields.jump_port`
- `proxy_ui.fields.jump_user`
- `proxy_ui.fields.resolve_locally`
- `proxy_ui.fields.use_proxy`
- `proxy_ui.open_global_proxy_settings`
- `proxy_ui.use_profile_proxy_settings`

## quiet_output.rs

- `quiet.hidden`
- `quiet.hide`
- `quiet.hide_similar`
- `quiet.line.N`
- `quiet.list`
- `quiet.show_again.N`
- `quiet_output.close`
- `quiet_output.copy_this_line`
- `quiet_output.copy_what_is_left`

## rdp_tab.rs

- `rdp.add`
- `rdp.computer.N.PATH`
- `rdp.computer.N.remove`
- `rdp.custom`
- `rdp.custom.ok`
- `rdp.custom.text`
- `rdp.height`
- `rdp.public`
- `rdp.width`
- `rdp_tab.custom_settings_editor.cancel`
- `rdp_tab.more.browse`
- `rdp_tab.more.command_parameters`
- `rdp_tab.more.console`
- `rdp_tab.more.full_screen`
- `rdp_tab.more.new`
- `rdp_tab.more.profile_path`
- `rdp_tab.more.share_clipboard`
- `rdp_tab.more.share_printers`
- `rdp_tab.more.share_smart_cards`
- `rdp_tab.more.smart_sizing`
- `rdp_tab.more.span`

## rdp_view.rs

- `rdp.screen`
- `rdp_view.maybe_show_cert_dialog.accept_overwrite`
- `rdp_view.maybe_show_cert_dialog.reject`

## remote_dialog.rs

- `remote_dialog.cancel`
- `remote_dialog.name`
- `remote_dialog.password`
- `remote_dialog.region`
- `remote_dialog.save`
- `remote_dialog.submit`
- `remote_dialog.url`
- `remote_dialog.username`
- `remote_dialog.workgroup`

## scrollback_search.rs

- `find.close`
- `find.next`
- `find.previous`
- `find.query`
- `scrollback_search.case_toggle.match_case`

## services_ui.rs

- `login.PROTOCOL`
- `login.add.N`
- `login.add.ssh`
- `login.service.N.PROTOCOL`
- `menu.fields.devices`
- `rdp.address`
- `rdp.domain`
- `serial.settings`
- `services_ui.PATH`
- `services_ui.fields.find_shares_on_the_network`
- `services_ui.fields.forget_it`
- `services_ui.fields.https`
- `services_ui.fields.path`
- `services_ui.forget_password`
- `services_ui.keep`
- `services_ui.login_fields.use_the_login_of_ssh`
- `services_ui.login_fields.user`
- `services_ui.open`
- `services_ui.password`
- `services_ui.port.KEY`
- `services_ui.rdp.more`
- `services_ui.remove`
- `services_ui.settings`
- `services_ui.ssh_line.abort`
- `services_ui.ssh_line.log_in`
- `services_ui.ssh_line.log_out`
- `services_ui.ssh_line.open_files`
- `services_ui.ssh_line.open_terminal`
- `services_ui.through_ssh.through`
- `vnc.address`
- `winrm.address`

## session_windows.rs

- `agents.pause`
- `workspace.attach`
- `workspace.divider.KEY`

## settings_dialogs.rs

- `settings.apply`
- `settings.body`
- `settings.cancel`
- `settings.child_windows`
- `settings.child_windows.P`
- `settings.closing`
- `settings.closing.quit`
- `settings.closing.tray`
- `settings.language`
- `settings.language.N`
- `settings.logout_behavior`
- `settings.logout_behavior.BEHAVIOR`
- `settings.page.PAGE`
- `settings.pages`
- `settings.popup_duration`
- `settings.popup_duration.D`
- `settings.profiles.comfortable`
- `settings.profiles.compact`
- `settings.profiles.flat`
- `settings.profiles.hostnameprefix`
- `settings.profiles.manual`
- `settings.profiles.name`
- `settings.profiles.recent`
- `settings.profiles.tag`
- `settings.snippet.KEY`
- `settings.ui_size`
- `settings.ui_size.S`
- `settings.vault_lock`
- `settings.vault_lock.MINUTES`
- `settings_dialogs.clear_search`
- `settings_dialogs.fields.add_snippet`
- `settings_dialogs.fields.agent_full_log`
- `settings_dialogs.fields.agent_journal`
- `settings_dialogs.fields.agent_refuse_unattended`
- `settings_dialogs.fields.choose_a_font_file`
- `settings_dialogs.fields.default_cols`
- `settings_dialogs.fields.default_rows`
- `settings_dialogs.fields.diagnostics_logging`
- `settings_dialogs.fields.fix_line_endings`
- `settings_dialogs.fields.font_size`
- `settings_dialogs.fields.live_numbers`
- `settings_dialogs.fields.offer_way_back`
- `settings_dialogs.fields.on_error`
- `settings_dialogs.fields.on_information`
- `settings_dialogs.fields.on_warning`
- `settings_dialogs.fields.parallel_transfers`
- `settings_dialogs.fields.path`
- `settings_dialogs.fields.prevent_sleep`
- `settings_dialogs.fields.restore_sessions`
- `settings_dialogs.fields.show_agent_files`
- `settings_dialogs.fields.show_agent_panel`
- `settings_dialogs.fields.transfer_connections`
- `settings_dialogs.fields.update_feed_url`
- `settings_dialogs.fields.vault_lock_with_windows`
- `settings_dialogs.fields.visit_summary`
- `settings_dialogs.fields.when_reconnecting`
- `settings_dialogs.search`

## sftp_tab.rs

- `drive.N.disconnect`
- `drive.N.open`
- `files.drive.LETTER`
- `files.drive.auto`
- `files.drive_letter`
- `files.drive_mapping`
- `files.mount_options`
- `files.pipeline`
- `files.version`
- `files.version.vV`
- `sftp_tab.choose_local_folder`
- `sftp_tab.mount_now`
- `sftp_tab.mountpoint`
- `sftp_tab.multithreaded`
- `sftp_tab.read_only`
- `sftp_tab.subsystem`
- `sftp_tab.unmount`
- `sftp_tab.windows_drive.connect_the_drive_now`
- `sftp_tab.windows_drive.drive_folder`
- `sftp_tab.windows_drive.read_only`

## sftp_ui/actions.rs

- `agent.follow`
- `sftp_ui.actions.sync_strip.leave_it`
- `sftp_ui.actions.sync_strip.replace_with_mine`
- `sync.stop`

## sftp_ui/background.rs

- `works.N.stop`
- `works.N.text`

## sftp_ui/delete.rs

- `delete.list`

## sftp_ui/pair.rs

- `menu.place`
- `place.computer`
- `place.list`
- `place.other`
- `place.retry`
- `place.server.KEY`
- `sftp_ui.pair.filter`
- `sftp_ui.pair.left_ui.cancel`
- `sftp_ui.pair.left_ui.edit_server`
- `sftp_ui.pair.left_ui.reconnect`
- `sftp_ui.pair.left_ui.show_this_computer`

## sftp_ui/permissions.rs

- `permissions.bit_MASK`
- `permissions.octal`
- `sftp_ui.permissions.apply_permissions`
- `sftp_ui.permissions.cancel`
- `sftp_ui.permissions.inside`
- `sftp_ui.permissions.stop`

## sftp_ui/queue.rs

- `menu.queue_menu.if_the_file_of_a_selected_transfer_exists`
- `menu.queue_menu.move_selected`
- `menu.queue_menu.remove`
- `menu.transfer_menu.if_target_exists`
- `queue.down`
- `queue.follow`
- `queue.follow_active`
- `queue.policy.N`
- `queue.up`
- `sftp_ui.queue.folder_conflict_ui.decide_later`
- `sftp_ui.queue.folder_conflict_ui.keep_the_existing_files`
- `sftp_ui.queue.folder_conflict_ui.replace_them`
- `sftp_ui.queue.queue_menu.finished`
- `sftp_ui.queue.queue_menu.pause_all_transfers`
- `sftp_ui.queue.queue_menu.resume_all_paused`
- `sftp_ui.queue.queue_menu.selected`
- `sftp_ui.queue.queue_menu.show_transfers`
- `sftp_ui.queue.queue_ui.clear_finished`
- `sftp_ui.queue.queue_ui.pause_all`
- `sftp_ui.queue.queue_ui.resume_all`
- `sftp_ui.queue.queue_ui.retry_failed`
- `sftp_ui.queue.transfer_conflict_ui.decide_later`
- `sftp_ui.queue.transfer_conflict_ui.for_all`
- `sftp_ui.queue.transfer_conflict_ui.keep_both`
- `sftp_ui.queue.transfer_conflict_ui.replace_file`
- `sftp_ui.queue.transfer_conflict_ui.skip_file`
- `sftp_ui.queue.transfer_menu.remove`
- `transfer.conflict.paths`
- `transfer.down`
- `transfer.policy.N`
- `transfer.up`
- `transfers.changed_names`
- `transfers.column`
- `transfers.item.N`
- `transfers.item.N.action`
- `transfers.item.N.progress`
- `transfers.list`

## sftp_ui/tail.rs

- `menu.end_menu.download_only_the_end`
- `tail.N`

## sftp_ui/view.rs

- `dialog.changes`
- `dialog.copy`
- `dialog.copy_list`
- `dialog.delete_extra`
- `dialog.difference`
- `dialog.dismiss`
- `dialog.dst`
- `dialog.folder`
- `dialog.hash`
- `dialog.link_path`
- `dialog.list`
- `dialog.mirror`
- `dialog.name`
- `dialog.preview`
- `dialog.remote`
- `dialog.rename`
- `dialog.restore`
- `dialog.skip`
- `dialog.src`
- `dialog.target_path`
- `dialog.version.KEY`
- `dialog.versions`
- `log.copy`
- `log.list`
- `menu.local.copy`
- `menu.local.cut`
- `menu.local.delete`
- `menu.local.explorer`
- `menu.local.mirror`
- `menu.local.new_file`
- `menu.local.new_folder`
- `menu.local.new_link`
- `menu.local.open_with`
- `menu.local.paste`
- `menu.local.rename`
- `menu.local.sync`
- `menu.log.clear`
- `menu.log.show`
- `menu.menu_bar.if_the_file_exists_on_the_other_server`
- `menu.remote.auto_refresh`
- `menu.remote.cache`
- `menu.remote.clear_cache`
- `menu.remote.clear_history`
- `menu.remote.copy`
- `menu.remote.cut`
- `menu.remote.delete`
- `menu.remote.download`
- `menu.remote.edit`
- `menu.remote.edit_with`
- `menu.remote.home`
- `menu.remote.list`
- `menu.remote.mirror`
- `menu.remote.move`
- `menu.remote.new_file`
- `menu.remote.new_folder`
- `menu.remote.new_link`
- `menu.remote.open`
- `menu.remote.open_with`
- `menu.remote.paste`
- `menu.remote.pause_new`
- `menu.remote.policy.N`
- `menu.remote.refresh`
- `menu.remote.rename`
- `menu.remote.stop`
- `menu.remote.up`
- `menu.window.browse`
- `menu.window.close`
- `menu.window.desktop`
- `menu.window.files`
- `menu.window.root`
- `menu.window.terminal`
- `recent.ACTION`
- `recent.folder.KEY`
- `recovery.KEY.N`
- `recovery.KEY.reopen`
- `session.N.files.N`
- `toolbar.browse`
- `toolbar.compare`
- `toolbar.follow_terminal`
- `toolbar.hidden`
- `transfers.resize`

## ssh_tab.rs

- `ssh.cipher`
- `ssh.compression`
- `ssh.connect_timeout`
- `ssh.gex_bits`
- `ssh.host_key`
- `ssh.keep_alive`
- `ssh.kex`
- `ssh.mac`
- `ssh_tab.algorithm_picker.use_client_defaults`
- `ssh_tab.only_post_quantum.only`
- `ssh_tab.prefer_zlib`
- `ssh_tab.ssh_timeouts`
- `ssh_tab.timeouts_dialog.close`
- `ssh_tab.timeouts_dialog.reset_to_defaults`

## system_ports.rs

- `ports.N.address`
- `ports.N.browse`
- `ports.N.copy`
- `ports.N.forward`
- `ports.N.stop`
- `ports.list`

## system_view.rs

- `system.attention`
- `system.attention.N.copy`
- `system.attention.N.text`
- `system.disks`
- `system.ports`
- `system.processes`
- `system.raw_output`
- `system_view.refresh_now`

## terminal.rs

- `context.ACTION`
- `context.list`
- `menu.ACTION`
- `menu.agent`
- `menu.broadcast`
- `menu.clear`
- `menu.pointer_actions.run_snippet`
- `menu.pointer_actions.snippets`
- `menu.read_screen`
- `menu.reconnect`
- `menu.split_down`
- `menu.split_right`
- `paste.ascii`
- `paste.cancel`
- `paste.confirm`
- `paste.lines`
- `paste.raw`
- `paste.text`
- `session.N.terminal.ID`
- `session.N.terminal.KEY.surface`
- `session.SESSION.terminal.ID.ACTION`
- `session.SESSION.terminal.KEY.scroll`
- `session.SESSION.terminal.KEY.to_the_end`
- `snippet.insert.KEY`
- `snippet.run.KEY`
- `sudo.offer`
- `terminal.ask_about_command.do_not_run`
- `terminal.ask_about_command.run_it`
- `terminal.pointer_actions.insert_suggestion`
- `terminal.pointer_actions.no_saved_snippets`
- `terminal.pointer_actions.save_session_log`
- `terminal.ui_with_panes.dismiss`

## terminal_settings.rs

- `terminal_settings.body`
- `terminal_settings.close`
- `terminal_settings.copy_snippet`
- `terminal_settings.cursor.SHAPE`
- `terminal_settings.cursor_blink`
- `terminal_settings.font_family`
- `terminal_settings.line_spacing`
- `terminal_settings.osc52_clipboard`
- `terminal_settings.paste_confirm_multiline`
- `terminal_settings.paste_strip_invisible`
- `terminal_settings.scrollback_lines`
- `terminal_settings.size`
- `terminal_settings.use_app_default`

## terminal_tab.rs

- `terminal.agent_forwarding`
- `terminal.alt_backspace`
- `terminal.alt_fn`
- `terminal.alt_shift_fn`
- `terminal.application_cursor`
- `terminal.beep`
- `terminal.clickable_links`
- `terminal.close_policy`
- `terminal.close_policy.never`
- `terminal.close_policy.normal`
- `terminal.color_scheme`
- `terminal.copy_on_select`
- `terminal.dimensions`
- `terminal.dimensions.close`
- `terminal.dimensions.columns`
- `terminal.dimensions.rows`
- `terminal.execute_remote_command`
- `terminal.opacity`
- `terminal.palette`
- `terminal.palette.default`
- `terminal.palette.item.KEY`
- `terminal.palette.search`
- `terminal.protocol`
- `terminal.protocol.N`
- `terminal.recording`
- `terminal.recordings`
- `terminal.remote_command`
- `terminal.window_title`
- `terminal.x11_display`
- `terminal.x11_forwarding`

## tunnels_ui.rs

- `tunnels_ui.add.N`
- `tunnels_ui.revert`
- `tunnels_ui.rule.N.N`
- `tunnels_ui.rule.N.bind_address`
- `tunnels_ui.rule.N.bind_port`
- `tunnels_ui.rule.N.comment`
- `tunnels_ui.rule.N.direction`
- `tunnels_ui.rule.N.remove`
- `tunnels_ui.rule.N.target`
- `tunnels_ui.save`

## unlock_tab.rs

- `unlock.luks`
- `unlock.remote`
- `unlock.wake`
- `unlock_tab.broadcast`
- `unlock_tab.identity_file`
- `unlock_tab.mac`
- `unlock_tab.port`
- `unlock_tab.unlock_before_connect`
- `unlock_tab.unlock_command`
- `unlock_tab.unlock_now`
- `unlock_tab.user`
- `unlock_tab.wait_for_boot_seconds`
- `unlock_tab.wait_seconds`

## visit_ui.rs

- `visit.list`
- `visit_ui.bar.i_have_seen_this`
- `visit_ui.bar.show`
- `visit_ui.window.close`

## vnc_view.rs

- `vnc.area`
- `vnc.ctrl_alt_del`
- `vnc.fit`
- `vnc.native`
- `vnc.screen`

## way_back_ui.rs

- `safety.cancel`
- `safety.close`
- `safety.leave`
- `safety.minutes.MINUTES`
- `safety.open`
- `safety.password`
- `safety.run`
- `safety.undo`
- `safety.without`
- `way_back.done`
- `way_back.duration`
- `way_back.keep`
- `way_back_ui.ask_before_leaving.cancel`
- `way_back_ui.bar.5_more_minutes`
- `way_back_ui.do_not_run`

## winrm_view.rs

- `winrm.password`
- `winrm_view.login.connect`
- `winrm_view.login.user`
- `winrm_view.problem.trust_this_certificate`
- `winrm_view.problem.use_port_5985`
