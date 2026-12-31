# Server mode S1: security review of the files of the client

The review that has to pass before the last part of S1 and before S2. It covers the file
server of the client, the list of allowed paths, the messages about changes, and the mount on
the server. The codes are those of [DESIGN.md](DESIGN.md). The connection below them was
reviewed in [s0-review.md](s0-review.md).

## Verdict

**Passed.** A hostile server got no byte of a file that is not in the list, and changed none.
No link led a program of the server out of the mount. No other account reached the mount or
the client program. The review found five faults. All are repaired, each with a test. What
stays is in "Accepted risks".

A lab on a server could not use shared folders, volumes with a host folder and workspaces then.
S2 has added the shared folders of Linux guests, and "Shared folders" at the end has the second
look at H8 and H9 for them. Volumes and workspaces need it when they come.

## The rules, point by point

The tests are in `src/client_files/tests.rs`, unless another file is named. "Live" means that
a hostile server tried it too, as described below.

| Rule | Place in the code | Tests | Live |
|---|---|---|---|
| F8, the list | `list.rs` `of_file`, `host_paths.rs` `each`, `tree.rs` `access` | `f8_the_list_has_what_the_lab_file_names_and_nothing_else`, `f8_the_server_can_ask_for_the_list_and_not_change_it`, `f8_f11_the_longest_path_decides_about_writing`, `f11_a_folder_with_a_protected_path_keeps_its_name`, `f11_only_a_folder_can_come_above_a_protected_path` | yes |
| F8, vmlab's own folders | `list.rs` `hide`, `served.rs` `View`, `server.rs` `place` and `is_above_own` | `f8_the_folders_of_vmlab_are_never_served`, `f8_the_working_data_of_the_other_labs_is_hidden_too`, `f8_the_folder_that_a_linked_vmlab_folder_leads_to_is_hidden`, `f8_a_link_on_the_way_to_a_folder_of_vmlab_stays`, `f8_another_path_to_the_folders_above_vmlabs_own_ones_changes_nothing` (new) | yes, with a second mount |
| F9, lists of running labs | `served.rs` `allow`, `release`, `keep` | `f9_a_running_lab_keeps_its_paths_until_it_is_down`, `f9_a_server_that_was_forgotten_does_not_come_back`, and those with `f9_` in `src/clientd.rs` | no |
| F10, the question | `cli/accept.rs`, `accepted.rs`, `served.rs` `allow` and `check` | `f10_outside_is_judged_by_the_real_path_after_all_links`, `f10_nothing_is_served_that_is_not_accepted_on_the_disk`, `f10_a_yes_that_is_taken_back_makes_no_right_larger` (new), and those with `f10_` in `src/cli/accept.rs` | yes, with a changed lab file |
| F11, each request | `server.rs` `find`, `open`, `may_write` | `f11_a_path_outside_of_the_list_is_refused`, `f11_a_path_that_is_not_plain_is_refused`, `f11_a_file_that_was_opened_to_read_cannot_be_written`, `f11_an_open_file_becomes_read_only_when_its_path_does` | yes |
| F12, links | `server.rs` `step`, `reopen` | `f12_a_link_is_shown_and_never_followed`, `f12_a_link_that_is_swapped_in_during_the_access_leads_nowhere`, `f12_the_server_finds_a_path_that_the_lab_file_names_through_a_link` | yes |
| F13, kinds of files | `server.rs` `reopen_file` | `f13_a_socket_a_pipe_and_a_device_are_shown_and_not_opened` | no |
| F14, errors | `server.rs` `list` | `f14_what_the_client_cannot_read_is_an_error`, `f14_a_large_folder_comes_in_parts_and_is_complete` | no |
| F15, new files | `server.rs` `new_mode`, `change` | `f15_a_new_file_belongs_to_the_user_and_has_the_usual_rights`, `f15_the_umask_of_the_command_is_known` in `src/clientd.rs` | no |
| F16, changes | `watch.rs` | `f16_after_a_gap_nothing_is_watched_and_the_server_hears_of_it`, `f16_nothing_is_told_of_a_folder_that_has_left_the_lab` (new), `f16_all_servers_together_watch_only_so_many_folders` (new) | yes |
| M2, M6, limits | `server.rs` `serve`, `message.rs` | `m2_a_server_that_takes_no_answers_gets_no_more_work_done` (new), `a_broken_message_ends_the_channel_and_not_the_connection`, `a_message_that_is_cut_or_too_long_is_broken` | yes |
| P5, the socket of the client program | `clientd.rs` `is_own`, `labd/one_shot.rs` `bind_private` | `accounts_are_who_the_kernel_says` in `tests/server_accounts.rs`, which now tries another account and root | in a container |
| F1, the mount for one account | `client_mount/fuse.rs` `mount`, `client_mount/mod.rs` `private_folder` | the same, which now tries two other accounts and root | in a container |
| F5, F6, F7, paths on the server | `client_paths.rs`, `client_mount/fuse.rs` `readlink` | `f6_a_link_that_comes_after_the_check_leads_no_program_to_the_server`, `f6_a_link_that_comes_and_goes_leads_no_program_to_the_server` (new), `f7_each_kind_of_path_in_a_lab_file_means_the_client` in `src/client_mount/tests.rs`; `f5_no_path_leads_out_of_the_mount` in `src/client_paths.rs` | with real mounts |

## What was tried by hand

A program took the place of the link daemon and sent what it wanted. The client was the real
one: `vmlab server add`, `vmlab validate` and its client program. Both ran in containers of
their own on a closed network, with the real port service between them. The private file, the
key and the read-only files of the client were the same after it.

| What | Result |
|---|---|
| 18 kinds of requests for each of 26 paths outside of the list: private files, the keys and lists of vmlab, `/etc`, `/proc`, `/dev`, paths with `..` and through links | All refused. The folders on the way show one name each and cannot be changed |
| Writes, renames, links and new rights for a folder and files that are read-only | All refused |
| 20 s in which a link to a private folder and a folder change places, up to 48 requests on the way at a time | 12,105 reads of the own file, 18,529 refusals, nothing of the private folder |
| Changes at the client in private folders, in `.vmlab` and in a folder that was moved out of the lab | No message names them. The change in the lab was told |
| A lab file that the server changed so that it names a private file | The next command at the client stops, names the path, and nothing is served |
| 20,000 requests for 1 MiB each, and no answer is taken | The client program has 90 MB of memory, and goes on when the answers are taken |
| 12 channels with broken messages | Each one ends. The client program serves the next one |
| A second mount of the disk with the home folder, and a lab in it | The keys and lists cannot be read, and the folders above them keep their names |

The programs of the server were tried with a real mount: `smbd` with `smbclient` as the guest,
`ffmpeg`, and the code with which vmlab-hv opens its disks. A lab with a shared folder cannot
run on a server yet, so no machine took part in this.

The fuzz target `client_files` (T41 in [fuzz-coverage.md](../../reviews/fuzz-coverage.md)) ran
for 65 minutes in three processes with the repaired code. It made 22.6 million inputs and
reached 9,822 edges, and found no crash, no hang, no lack of memory and no breach of its
rules. In its last 14 minutes it found two new edges.

## Faults that are repaired

| | Rule | What holds now |
|---|---|---|
| V1 | M2 | A request counts until its answer is out, so a server that takes no answers cannot fill the memory of the client |
| V2 | F16, N3 | The server hears nothing more of a folder that has left the lab, also when nobody watched the folder that was moved |
| V3 | F10 | To take a yes back makes no right larger |
| V4 | F8 | The folders above vmlab's own ones keep their names and places by each path that leads to them |
| V5 | F16 | The limit for watched folders holds for all servers together |

`DESIGN.md` has each of these rules.

## Accepted risks

N1 to N9 of the design stay as they are, and N4 matters most here. The review adds these:

| | Risk | Why it is accepted |
|---|---|---|
| R1 | The lab folder is served with all that is in it, also when it holds other labs or is the home folder. Only vmlab's own folders and the `.vmlab` of the labs in use stay hidden | The user chooses the folder. A lab should have a folder of its own |
| R2 | A yes for a folder with the right to write holds for all in it. When the lab file does not name a read-only path in it any more, that path can be written | The question names the folder and the right. The design says so now (F10) |
| R3 | A server can keep the client busy with 16 requests at a time, fill its disk, and hold up to 65,536 files open | The limits hold for each server. Only a paired server can do it, and `vmlab server forget` ends it |
| R4 | A server learns the times and the size of the folders on the way to an allowed path | The mount needs them, and no names of other files are among them |

## Shared folders of guests (S2)

H8 is a program that swaps a path after the check of vmlab. H9 is a guest that uses its shares
badly. With a share on the lab folder, one guest can be both.

| What a guest can try | What holds | Tests |
|---|---|---|
| Swap a part of a path for a link to a folder of the server, while vmlab, vmlab-hv and `smbd` open files by it | The mount shows no program where the link leads (F6). No file of the server was opened, watched with inotify | `server.share.swap` in `e2e/scenarios/server_shares.py`: a real guest swaps a folder for one minute |
| The same with a Windows guest, whose files `smbd` opens. Swap also the folder above a share, while the guest connects to it | The same (F6) | `server.windows.swap` in `e2e/scenarios/server_shares_windows.py`: a Linux guest and a program of the client swap for one minute |
| Swap a folder that holds a path which the lab file names, such as an ISO image | The client refuses it, because a read-only path may not leave its place (F8) | the same |
| Make a link in the share and read through it | The guest follows it in its own tree, and gets a file of its own or none | `server.share`, and `the_guest_gets_what_a_hidden_link_says` in `mount_tests.rs` of the virtio-fs device |
| Write to a read-only share, also after `mount -o remount,rw` | Refused three times: by the guest, by vmlab-hv and by the client. The last one holds also when the server is hostile | `server.share.readonly` |
| Name a private file in the lab file | The next command at the client asks the user (F10), and nothing starts | `server.share.swap` |
| Put a very large file in the place of the lab file | vmlab reads at most 16 MiB of a lab file and of each import, and says so | `a_lab_file_that_is_too_large_is_refused` in `src/config/mod.rs` |

One more risk is accepted:

| | Risk | Why it is accepted |
|---|---|---|
| R5 | A guest with a writable share on the lab folder can change the lab file and the scripts in it. They run at the next command | A local lab refuses a share on the lab folder only for the sake of `.vmlab`, which is not in the folder here. A share on a folder of its own avoids it, and the manual says so |
