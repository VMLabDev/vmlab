//! `vmlab server`: server mode (PRD §23.6). Unfinished, and in no release.

use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context as _, Result, bail};
use chrono::TimeZone as _;
use clap::Subcommand;
use vmlab_link::accounts::{Caller, ClientInfo, FOLDER, PairingEnd};
use vmlab_link::pairing::ServerAddress;

use super::lab::rt;
use super::server_setup::{self, Choice};
use super::text;
use crate::clientd::{self, Down};
use crate::known_servers::{Pairing, Servers, own_name};
use crate::version::BUILD;

/// Server mode (PRD §23).
#[derive(Subcommand)]
pub enum ServerCmd {
    /// Unfinished: turn server mode on for this machine, and start it with the
    /// machine (root only)
    ///
    /// Prints each file, account and unit before it makes them, and asks. Run
    /// again, it only does what is missing or old, and keeps the port and the
    /// address. It changes no firewall: the port must be opened by hand.
    Install {
        /// The address that a pairing gives to the clients: a name or an IP
        /// address [default: the one with the default route]
        #[arg(long, value_name = "HOST[:PORT]")]
        address: Option<String>,
        /// The TCP port [default: 8655]
        #[arg(long, value_parser = clap::value_parser!(u16).range(1024..))]
        port: Option<u16>,
        /// Do not ask
        #[arg(long, short)]
        yes: bool,
    },
    /// Unfinished: take back what `install` made (root), or stop the daemon of
    /// your account (every other user)
    ///
    /// Running machines go on. As root it asks before it deletes the key of the
    /// server and the list of clients; with `--yes` they stay.
    Uninstall {
        /// Delete the key of the server and the list of clients too
        #[arg(long)]
        all: bool,
        /// Do not ask
        #[arg(long, short)]
        yes: bool,
    },
    /// Unfinished: show whether this machine is a server, and the servers that it
    /// knows
    Status,
    /// Unfinished: allow an account of this machine to use server mode (root
    /// only)
    ///
    /// The port service must run. An account that is not allowed can neither
    /// pair a client nor be reached from outside.
    Allow {
        /// The name of the account
        user: String,
    },
    /// Unfinished: take the right of an account back, and remove all of its
    /// clients (root only)
    ///
    /// Connections of these clients are cut at once. Running machines go on.
    Disallow {
        /// The name of the account, as it was allowed
        user: String,
    },
    /// Unfinished: give the server a new key, when somebody else may have the
    /// old one (root only)
    ///
    /// All connections and open pairings end, and no client can connect until it
    /// has paired again. `vmlab server pair --replace <client>` in the account
    /// of the client keeps its labs. Running machines go on.
    NewKey {
        /// Do not ask
        #[arg(long, short)]
        yes: bool,
    },
    /// Unfinished: on the server, pair another machine with your account
    ///
    /// Prints the command to run on the other machine. It works once and for 10
    /// minutes. Who reads it in this time can pair in your place, so send it
    /// only through a way that you trust. The paired machine can do what your
    /// account can do through vmlab.
    Pair {
        /// Give a client that is in the list a new key in place of a new
        /// client: its name or its number
        #[arg(long, value_name = "CLIENT")]
        replace: Option<String>,
        /// End the pairing that is open
        #[arg(long, conflicts_with = "replace")]
        cancel: bool,
    },
    /// Unfinished: on the server, list the paired clients of your account (root:
    /// of all accounts)
    Clients,
    /// Unfinished: on the server, remove a paired client of your account (root:
    /// of any account)
    ///
    /// Its connection is cut at once. Running machines go on, and what the
    /// client did before stays.
    Remove {
        /// The name of the client or its number, from `vmlab server clients`
        client: String,
    },
    /// Unfinished: pair this machine with a server, by the command that `vmlab
    /// server pair` printed there
    Add {
        /// The address of the server: a name or an IP address, and `:` with a
        /// port
        address: String,
        /// The fingerprint of the server's key
        #[arg(long, value_name = "FINGERPRINT")]
        key: String,
        /// The one-time code
        #[arg(long)]
        code: String,
        /// The name for this machine at the server [default: its host name]
        #[arg(long)]
        name: Option<String>,
        /// The name for the server on this machine [default: the server's own
        /// name]
        #[arg(long = "as", value_name = "SERVER")]
        server: Option<String>,
    },
    /// Unfinished: list the servers that this machine is paired with, and
    /// whether they are there
    List,
    /// Unfinished: choose the server for the lab in this folder
    ///
    /// The choice is kept in your own settings and not in `vmlab.wcl`. A command
    /// can name another server with `--server`, and `--server=` is this machine.
    Use {
        /// The name of the server, from `vmlab server list`
        #[arg(required_unless_present = "local")]
        server: Option<String>,
        /// Run this lab on this machine again
        #[arg(long, conflicts_with = "server")]
        local: bool,
    },
    /// Unfinished: accept that a server uses the paths outside of the lab folder
    /// that the lab file in this folder names
    ///
    /// Shows each path that waits for a yes, and asks. With paths it asks
    /// nothing and accepts only these, so it needs no terminal. The yes is kept
    /// in your own settings, and holds for this lab folder.
    Accept {
        /// The paths, as vmlab has shown them [default: ask for each one]
        paths: Vec<std::path::PathBuf>,
        /// Accept too that the server changes these paths, where the lab file
        /// says so
        #[arg(long, requires = "paths")]
        write: bool,
    },
    /// Unfinished: delete the key and the entry of a server on this machine
    ///
    /// The server still lists this machine until `vmlab server remove` there.
    Forget {
        /// The name of the server, from `vmlab server list`
        server: String,
    },
}

pub fn cmd_server(cmd: ServerCmd) -> Result<()> {
    eprintln!("Server mode is not finished. Do not use it yet.");
    rt()?.block_on(async {
        match cmd {
            ServerCmd::Install { address, port, yes } => {
                server_setup::install(Choice { port, address }, yes).await
            }
            ServerCmd::Uninstall { all, yes } => server_setup::uninstall(yes, all),
            ServerCmd::Status => status().await,
            ServerCmd::List => {
                print!("{}", server_table(&known().await?));
                Ok(())
            }
            ServerCmd::Use { server, .. } => choose(server.as_deref()),
            ServerCmd::Accept { paths, write } => super::accept::accept(&paths, write),
            ServerCmd::Forget { server } => forget(&server),
            ServerCmd::Allow { user } => allow(&user).await,
            ServerCmd::Disallow { user } => disallow(&user).await,
            ServerCmd::NewKey { yes } => new_key(yes).await,
            ServerCmd::Pair { cancel: true, .. } => cancel().await,
            ServerCmd::Pair { replace, .. } => pair(replace.as_deref()).await,
            ServerCmd::Clients => clients().await,
            ServerCmd::Remove { client } => remove(&client).await,
            ServerCmd::Add {
                address,
                key,
                code,
                name,
                server,
            } => {
                // Read here, because clap would show a wrong value again.
                let pairing = Pairing {
                    address: address.parse::<ServerAddress>()?,
                    key: key.parse().context("--key")?,
                    code: code.parse().context("--code")?,
                    client: name.unwrap_or_else(own_name),
                    server,
                };
                add(pairing).await
            }
        }
    })
}

/// The port service of this machine.
async fn service() -> Result<Caller> {
    Ok(Caller::connect(Path::new(FOLDER), BUILD).await?)
}

/// A text of somebody else, on the terminal.
fn shown(text: &str) -> std::borrow::Cow<'_, str> {
    text::shown(text, &[])
}

async fn allow(user: &str) -> Result<()> {
    let (account, uid) = service().await?.allow(user).await?;
    println!(
        "The account {} (uid {uid}) may use server mode.",
        shown(&account)
    );
    // The name that the administrator typed, and none that the service says (H10).
    server_setup::start_without_login(user);
    Ok(())
}

async fn disallow(user: &str) -> Result<()> {
    let (account, uid, clients) = service().await?.disallow(user).await?;
    println!(
        "The account {} (uid {uid}) may not use server mode any more. Its clients are removed: \
         {clients}.",
        shown(&account)
    );
    server_setup::say_that_it_lingers(&account);
    Ok(())
}

async fn new_key(yes: bool) -> Result<()> {
    // Who may not do it is told so before the question.
    let service = service().await?;
    if nix::unistd::geteuid().is_root()
        && !yes
        && !server_setup::confirm(
            "All clients of all accounts lose their connection and have to pair again. Go on?",
        )?
    {
        bail!("Nothing was changed.");
    }
    drop(service);
    let (key, clients) = self::service().await?.new_key().await?;
    println!(
        "The server has a new key: {key}\nClients that have to pair again: {clients}. Each user \
         sees the own ones with `vmlab server clients`, and runs `vmlab server pair --replace \
         <client>` for each of them. So a client keeps its labs."
    );
    Ok(())
}

fn pairing_target(address: &ServerAddress) -> (String, &'static str) {
    if address
        .host
        .parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_unspecified())
    {
        (
            format!("SERVER:{}", address.port),
            "\nReplace SERVER with the server's name or IP address (in brackets for IPv6).",
        )
    } else {
        (address.to_string(), "")
    }
}

async fn pair(replace: Option<&str>) -> Result<()> {
    let (offer, waiting) = service().await?.pair(replace).await?;
    if offer.replaced {
        println!(
            "The older pairing of this account has ended. Its command does not work any more."
        );
    }
    // After the service has said that this account may use server mode.
    server_setup::start_for_user();
    let (target, hint) = pairing_target(&offer.address);
    println!(
        "Run this on your own machine within {} minutes. It works once.{hint}\n\n  \
         vmlab server add {target} --key {} --code {}\n\n\
         Waiting. Ctrl-C ends only the waiting, and `vmlab server pair --cancel` the pairing.",
        offer.seconds / 60,
        offer.key,
        offer.code.reveal()
    );
    match waiting.end().await? {
        Ok(client) => {
            println!("Paired: \"{}\" ({})", shown(&client.name), client.number);
            Ok(())
        }
        Err(PairingEnd::Expired) => {
            bail!("The time is over and no machine has paired. Run `vmlab server pair` again.")
        }
        Err(PairingEnd::Replaced) => bail!("A newer `vmlab server pair` has ended this pairing."),
        Err(PairingEnd::Cancelled) => bail!("The pairing was cancelled."),
        Err(PairingEnd::Failed | PairingEnd::Other) => {
            bail!("The port service has ended the pairing. Its log has the reason.")
        }
    }
}

async fn cancel() -> Result<()> {
    let open = service().await?.cancel_pairing().await?;
    println!(
        "{}",
        if open {
            "The pairing has ended. Its command does not work any more."
        } else {
            "No pairing of this account is open."
        }
    );
    Ok(())
}

async fn clients() -> Result<()> {
    let clients = service().await?.clients().await?;
    print!("{}", table(&clients, nix::unistd::geteuid().is_root()));
    Ok(())
}

/// The list of clients. Root sees whose they are.
fn table(clients: &[ClientInfo], accounts: bool) -> String {
    if clients.is_empty() {
        return "No client is paired.\n".to_owned();
    }
    let time = |seconds: u64| {
        let time = i64::try_from(seconds).ok();
        let time = time.and_then(|time| chrono::Local.timestamp_opt(time, 0).single());
        time.map_or_else(
            || "-".to_owned(),
            |time| time.format("%Y-%m-%d %H:%M").to_string(),
        )
    };
    let mut rows =
        vec![["NAME", "ACCOUNT", "NUMBER", "PAIRED", "LAST CONNECTION"].map(String::from)];
    rows.extend(clients.iter().map(|client| {
        let last = client.last.map(|last| {
            let state = if client.connected { ", up" } else { "" };
            format!("{} from {}{state}", time(last.time), last.address)
        });
        [
            shown(&client.name).into_owned(),
            shown(&client.account).into_owned(),
            client.number.to_string(),
            client.paired.map_or_else(|| "-".to_owned(), time),
            last.unwrap_or_else(|| "-".to_owned()),
        ]
    }));
    let width = |column: usize| {
        let cells = rows.iter().map(|row| row[column].chars().count());
        cells.max().unwrap_or(0)
    };
    let widths = [0, 1, 2, 3].map(width);
    let mut out = String::new();
    for [name, account, number, paired, last] in &rows {
        let _ = write!(out, "{name:<0$} ", widths[0]);
        if accounts {
            let _ = write!(out, "{account:<0$} ", widths[1]);
        }
        let _ = writeln!(
            out,
            "{number:<0$} {paired:<1$} {last}",
            widths[2], widths[3]
        );
    }
    out
}

/// A server that this machine knows, for the list: name, address, account and
/// state.
type Row = [String; 4];

/// Asks for all servers at the same time.
async fn known() -> Result<Vec<Row>> {
    let servers = Servers::open()?;
    let mut rows = Vec::new();
    let mut asked = tokio::task::JoinSet::new();
    for (place, name) in servers.names()?.into_iter().enumerate() {
        let (address, account) = match servers.load(&name) {
            Ok(known) => (known.address.to_string(), known.account),
            Err(error) => {
                let state = text::report(&format!("{error:#}")).into_owned();
                rows.push([name, "-".into(), "-".into(), state]);
                continue;
            }
        };
        let account = account.as_deref().map_or("-".into(), shown).into_owned();
        rows.push([name.clone(), address, account, String::new()]);
        asked.spawn(async move { (place, clientd::state(&name).await) });
    }
    while let Some(answer) = asked.join_next().await {
        let (place, state) = answer?;
        rows[place][3] = match state {
            Ok(build) => format!("up, vmlab {}", shown(&build)),
            Err(error) => match error.downcast_ref::<Down>() {
                Some(down) => down.short.clone(),
                None => text::report(&format!("{error:#}")).into_owned(),
            },
        };
    }
    Ok(rows)
}

fn server_table(servers: &[Row]) -> String {
    if servers.is_empty() {
        return "This machine is paired with no server.\n".to_owned();
    }
    let head = ["NAME", "ADDRESS", "ACCOUNT", "STATE"].map(String::from);
    let width = |column: usize| {
        let cells = servers.iter().chain([&head]);
        let widths = cells.map(|row| row[column].chars().count());
        widths.max().unwrap_or(0)
    };
    let widths = [0, 1, 2].map(width);
    let mut out = String::new();
    for [name, address, account, state] in [&head].into_iter().chain(servers) {
        let _ = writeln!(
            out,
            "{name:<0$} {address:<1$} {account:<2$} {state}",
            widths[0], widths[1], widths[2]
        );
    }
    out
}

async fn status() -> Result<()> {
    println!("This machine as a server");
    for (part, state) in server_setup::state().await {
        println!("  {part}: {}", text::report(&state));
    }
    println!("\nThis machine as a client");
    for line in server_table(&known().await?).lines() {
        println!("  {line}");
    }
    if let Some(server) = crate::known_servers::chosen_here()? {
        println!("  The lab in this folder uses \"{}\".", shown(&server));
    }
    Ok(())
}

/// Chooses the server for the lab around the present folder, or this machine.
fn choose(server: Option<&str>) -> Result<()> {
    let folder = std::env::current_dir().context("finding the present folder")?;
    let lab = crate::paths::find_lab_root(&folder)?;
    let before = Servers::open()?.choose(&lab, server)?;
    let lab = lab.display();
    match (server, before) {
        (Some(server), _) => println!(
            "The lab in {lab} uses the server \"{server}\" now. Commands that do not work with a \
             server yet say so."
        ),
        (None, Some(before)) => println!(
            "The lab in {lab} runs on this machine again, and not on \"{}\".",
            shown(&before)
        ),
        (None, None) => println!("The lab in {lab} runs on this machine already."),
    }
    Ok(())
}

fn forget(server: &str) -> Result<()> {
    let labs = Servers::open()?.forget(server)?;
    println!(
        "The key for the server \"{server}\" is deleted. The server still lists this machine: \
         remove it there with `vmlab server remove`."
    );
    if !labs.is_empty() {
        println!(
            "These labs still use it, and their commands fail until you choose again with `vmlab \
             server use` in their folder:"
        );
        for lab in labs {
            println!("  {}", lab.display());
        }
    }
    Ok(())
}

async fn remove(client: &str) -> Result<()> {
    let client = service().await?.remove(client).await?;
    println!(
        "Removed \"{}\" ({}) of the account {}.{}",
        shown(&client.name),
        client.number,
        shown(&client.account),
        if client.connected {
            " Its connection was cut."
        } else {
            ""
        }
    );
    Ok(())
}

async fn add(pairing: Pairing) -> Result<()> {
    let paired = Servers::open()?.pair(pairing).await?;
    let account = match &paired.account {
        Some(account) => format!(" as the account {}", shown(account)),
        None => String::new(),
    };
    println!("Paired with the server \"{}\"{account}.", paired.server);
    if paired.renewed {
        println!(
            "It takes the place of the older pairing that was here. If `vmlab server clients` on \
             the server still shows the old one, remove it there."
        );
    }
    if let Err(why) = paired.first {
        let why = why.message(&paired.server);
        eprintln!("Nothing works yet. {}", text::report(&why));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use vmlab_link::accounts::{ClientNumber, LastConnection};

    use super::*;

    #[test]
    fn pairing_names_the_host_to_replace_only_for_wildcard_listeners() {
        for addr in ["0.0.0.0:1234", "[::]:1234"] {
            let (target, hint) = pairing_target(&addr.parse().unwrap());
            assert_eq!(target, "SERVER:1234");
            assert!(hint.contains("Replace SERVER"));
        }
        for addr in ["lab.example:1234", "[2001:db8::1]:1234"] {
            assert_eq!(pairing_target(&addr.parse().unwrap()), (addr.into(), ""));
        }
    }

    #[test]
    fn the_list_of_servers_has_its_columns() {
        let row = |words: [&str; 4]| words.map(String::from);
        let rows = [
            row(["lab", "192.0.2.7:8655", "alice", "up, vmlab 1.0"]),
            row(["far-away", "a:1", "-", "not reachable"]),
        ];
        let table = server_table(&rows);
        let lines: Vec<&str> = table.lines().collect();
        assert_eq!(lines[0], "NAME     ADDRESS        ACCOUNT STATE");
        assert_eq!(lines[2], "far-away a:1            -       not reachable");
        assert!(server_table(&[]).contains("no server"));
    }

    #[test]
    fn the_list_of_clients_shows_accounts_to_root_and_no_control_characters() {
        let client = ClientInfo {
            number: ClientNumber([0xab; 16]),
            name: "lap\u{202e}top".into(),
            account: "alice".into(),
            connected: true,
            paired: None,
            last: Some(LastConnection {
                time: 1_800_000_000,
                address: "192.0.2.7".parse().unwrap(),
            }),
        };
        let own = table(std::slice::from_ref(&client), false);
        assert!(!own.contains("alice") && !own.contains("ACCOUNT"), "{own}");
        assert!(own.contains(&"ab".repeat(16)), "{own}");
        assert!(own.contains("from 192.0.2.7, up"), "{own}");
        assert!(!own.contains('\u{202e}'), "{own}");
        let all = table(&[client], true);
        assert!(all.contains(" alice "), "{all}");
        assert_eq!(table(&[], true), "No client is paired.\n");
    }
}
