# Server mode S0: security review

The review that [PLAN.md](PLAN.md) asks for before S1 starts. It covers the encrypted
connection, the pairing, the port service, the link daemon and the client program. The
codes are those of [DESIGN.md](DESIGN.md).

## Verdict

**Passed.** Nobody without a paired key reached anything of an account, and no account
reached another one. The review found six faults. All are repaired, each with a test. None of
them let somebody without a key in. What stays is in "Accepted risks".

S1 to S4 add files, ports, consoles, the clipboard and the microphone. H7, H8 and H9
need a review again then (section 12.4 of the design).

## The threat model, point by point

The tests are in `server/link/src/`, `server/port/src/`, `server/port/tests/`,
`src/` and `tests/server_accounts.rs`. "Live" means that it was also tried by hand, as
described below.

| | Attacker | Held in the code | Tests | Live |
|---|---|---|---|---|
| H1 | On the network, without a key | `tls.rs` `Server::new` and `CheckClient`; `gate.rs`; `service.rs` | `a_client_that_is_not_in_the_list_gets_nothing`, `a_client_without_a_key_is_refused`, `a_client_with_an_unknown_key_is_told_only_that`, `a_public_key_without_its_private_one_is_worth_nothing` (new), `an_older_tls_version_is_refused_on_both_sides`, `bytes_that_are_no_handshake_are_refused`, `a_handshake_may_not_be_longer_than_its_limit`, `an_address_has_eight_unknown_connections_and_known_ones_stay`, `a_full_table_makes_room_and_does_not_touch_known_connections`, `its_memory_stays_below_64_mib_when_strangers_use_all_limits` | yes |
| H2 | A machine that pretends to be the server | `tls.rs`, the check of the server's key; `known_servers.rs`, the order of A2 | `a_server_with_a_wrong_key_gets_nothing_from_the_client`, `a_server_with_another_key_gets_no_code`, `a_public_key_without_its_private_one_is_worth_nothing` (new) | yes |
| H3 | With the pairing command | `pairings.rs`; `service.rs` | `a_code_holds_for_ten_minutes_and_one_time`, `a_code_that_two_clients_use_at_once_pairs_one`, `a_code_that_is_too_old_is_refused`, `each_refusal_of_a_pairing_has_its_byte`, `a_pairing_that_cannot_be_written_does_not_hold` | yes |
| H4 | A removed client | `service.rs` `remove`, `disallow`, `take_away` | `an_account_sees_and_removes_only_its_own_clients`, `a_new_key_for_a_client_keeps_its_number_and_ends_the_old_key`, `an_account_that_is_not_allowed_any_more_loses_all`, `what_is_taken_away_is_gone_also_when_the_disk_is_full` (new) | yes |
| H5 | Another user of the server, or a system account | `accounts.rs`, both checks of the socket; `service.rs`, the uid of the kernel; `key.rs` | `accounts_are_who_the_kernel_says` (real accounts), `a_claim_to_be_somebody_else_changes_nothing`, `an_account_that_is_not_allowed_gets_nothing`, `only_root_allows_accounts_and_root_itself_cannot_register`, `the_caller_trusts_only_a_socket_of_the_account_that_answers`, `the_socket_is_made_again_but_not_where_others_can_write`, `a_uid_that_now_belongs_to_somebody_else_has_no_clients` | yes |
| H6 | A paired client that wants another account | `service.rs`: the key gives the client, and the client gives the account. `relay.rs` reads nothing | `each_client_reaches_only_the_link_daemon_of_its_account`, `status_comes_from_the_link_daemon_of_the_clients_account`, `a_link_daemon_that_takes_nothing_holds_up_only_its_own_clients` | yes |
| H10 | A program that broke the port service | `server_setup.rs` `port_unit` and `read_of_service` | `the_port_service_has_few_rights` (new), `root_reads_only_a_plain_file_of_the_service` (new) | the unit runs |
| H11 | Another account on the client | `clientd.rs`, `known_servers.rs`, `key.rs` | `the_folder_is_closed_for_others`, `a_key_file_that_is_not_safe_is_refused_and_stays`, `a_key_is_made_once_with_mode_0600_and_read_back` | yes |

For S0 the parts of H7 and H8 that exist were looked at too: `a_side_that_breaks_a_rule_loses_the_connection`,
`opening_and_giving_up_in_a_loop_fills_nothing`, `a_message_has_its_limit`,
`a_lab_and_the_variables_are_checked_on_the_server`,
`a_server_cannot_steer_the_terminal_of_the_client` and
`a_server_cannot_choose_a_place_outside_of_its_folder`.

## What was tried by hand

Two virtual machines with Debian 13 in a lab of vmlab: a server with two allowed accounts
and one that is not allowed, and a client with two accounts. The client side also used
`openssl` and programs of its own, so that the rules were not checked by our own client.

| What | Result |
|---|---|
| No key, an unknown key, a key of another kind, TLS 1.2, only certificates | Refused in the handshake with an alert. No byte of ours comes back |
| An unknown key while a pairing is open | One answer byte, the same for each wrong code |
| The key of a client after its removal | Cut off at once and refused from then on |
| A client with the key for one account | Reaches this account only |
| The pairing command used again, by another account | "The code is wrong, too old or used" |
| The pairing command with another fingerprint | Refused before the code is sent |
| Another machine at the address of a paired server | Refused before a byte of ours is sent. The message says that the key is another one |
| An account that is not allowed, at the local socket | One answer to each request: not allowed |
| An allowed account, with the names and numbers of another one | Its own data only. It cannot allow, disallow, remove or replace for others |
| Another user at the files, sockets, folders and processes of the first one and of the service | Permission denied |
| Another account of the client at the socket of the client program and at the keys | Permission denied |
| 200 silent connections from one address | 8 stay, and after 13 s none |
| 800 half handshakes from 40 addresses | The paired client works on, and can also connect again |
| 190,000 connections in 15 s from 20 addresses | The paired client works on. The service has 12 MB of memory before and after, and did not start again |
| Broken hello, broken frames, frames against the state, 2,000 channels at once | The connection of this client ends with its reason. The link daemon and the other account go on |
| Commands that may not run over the connection, other variables, another lab, a second `--server` | Refused on the server |
| The list of clients cannot be written | See K5 below |

The fuzz target `link` (T40 in [fuzz-coverage.md](../../reviews/fuzz-coverage.md)) ran for
65 minutes in three processes, from the corpus of its first run. It made 7.3 million
inputs and reached 2,074 edges, and found no crash, no hang, no lack of memory and no breach
of its rules. In its last minutes the coverage grew no more, and the count of features
grew by little.

## Keys and codes

- The private key of each side is in its own file only (mode 0600, in a folder of mode
  0700). It is in no log, no message, no list of arguments and no `Debug` output
  (`no_output_has_the_private_key`).
- The code is in memory as its hash, and in no log. The user sees it one time, in the
  output of `pair`.
- `vmlab server add` has the code as an argument. So it is in the shell history and, while
  the command runs, in the process list of the client. The code is useless after its use, after
  10 minutes, after `--cancel` and after a new `pair`. The use was tried by hand, and the
  others have a test (`a_pairing_outlives_who_waits_and_ends_by_a_new_one_or_cancel`,
  `a_code_that_is_too_old_is_refused`).
- The log of the service names accounts, clients and addresses. That of the client program
  names servers, addresses and builds.

## TLS and new packages

- `rustls` 0.23.49 with `tokio-rustls` 0.26.6 and `aws-lc-rs` 1.18.1. The code sets the
  version (1.3 only), the suites, the key exchange (X25519MLKEM768, then X25519) and the
  kinds of keys itself. Tickets, resumption, early data and the key log are off on both
  sides. A foreign client saw the same from outside.
- The check of the other side's signature is the one of the library. Only the comparison of the
  key is ours.
- S0 brought no new package for TLS. The port service has 101 packages in all.
- The RustSec database on 2026-12-29 has no entry for these versions of the TLS packages
  (C8). It has entries for three others below the port service. None of them can be reached
  there: `serde_json` 1.0.151 (updated to 1.0.157 all the same, because it reads what
  others send), `rustix` 1.1.5 (extended attributes, which nothing here reads) and `tokio`
  1.53.1 (`AsyncFd` with a descriptor that it does not own, and ours are owned).

## Faults that are repaired

| | Rule | What holds now |
|---|---|---|
| F1 | K5, K9 | A client or an account that is removed is cut off also when the list cannot be written. The command says that the write is missing, and the service tries it again each minute. K5 of the design changed for this |
| F2 | Log of the service | The name that a client gives itself stays inside of its quotes in each line |
| F3 | B1 | `server install` looks at the folder of the program also when the program is there already |
| F4 | B2, H10 | The unit of the port service has fewer rights and makes no memory dump. `systemd-analyze security` gives 1.3 and gave 3.7 |
| F5 | H10 | `server uninstall`, which runs as root, follows no link in the folder of the service and reads only a plain file of a limited size |
| F6 | B3 | With `XDG_CONFIG_HOME` set only in the shell, `pair` puts the units where systemd looks for them |

The manual now also says how to change the folders and the `PATH` that the units keep.

## Accepted risks

N1 to N9 of the design stay as they are. The review adds these:

| | Risk | Why it is accepted |
|---|---|---|
| R1 | The limits for unknown connections count for each address. Machines behind one address, and all accounts of one client machine, share them | A connection that is up is not touched, and a paired client tries again by itself. Else see N7 |
| R2 | A paired client that connects again and again writes a line into the log each time | It is trusted like its account (N5). The journal has its own limit for its size |
| R3 | A removal that could not be written is lost when the port service starts again before the write works | The command and the log say so. To stop the service instead would cut the other accounts |
| R4 | The words of a command are in the process list of the server while it runs, as with a local command | Today only `status` runs. S1 has to look at it before it lets commands with a password through |
| R5 | A pairing whose answer is lost can leave a client in the list whose key nobody has | The client says so and names the command that removes it |
