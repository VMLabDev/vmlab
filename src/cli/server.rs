//! `vmlab server`: server mode (PRD §23.6). Unfinished, and in no release.

use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context as _, Result, bail};
use chrono::TimeZone as _;
use clap::Subcommand;
use vmlab_link::accounts::{Caller, ClientInfo, FOLDER, PairingEnd};
use vmlab_link::pairing::ServerAddress;

use super::lab::rt;
use super::text;
use crate::known_servers::{First, Pairing, Servers, own_name};
use crate::version::BUILD;

/// Server mode (PRD §23).
#[derive(Subcommand)]
pub enum ServerCmd {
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
}

pub fn cmd_server(cmd: ServerCmd) -> Result<()> {
    eprintln!("Server mode is unfinished and not in any release.");
    rt()?.block_on(async {
        match cmd {
            ServerCmd::Allow { user } => allow(&user).await,
            ServerCmd::Disallow { user } => disallow(&user).await,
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
    Ok(())
}

async fn disallow(user: &str) -> Result<()> {
    let (account, uid, clients) = service().await?.disallow(user).await?;
    println!(
        "The account {} (uid {uid}) may not use server mode any more. Its clients are removed: \
         {clients}.",
        shown(&account)
    );
    Ok(())
}

async fn pair(replace: Option<&str>) -> Result<()> {
    let (offer, waiting) = service().await?.pair(replace).await?;
    if offer.replaced {
        println!(
            "The older pairing of this account has ended. Its command does not work any more."
        );
    }
    println!(
        "Run this on your own machine within {} minutes. It works once.\n\n  \
         vmlab server add {} --key {} --code {}\n\n\
         Waiting. Ctrl-C ends only the waiting, and `vmlab server pair --cancel` the pairing.",
        offer.seconds / 60,
        offer.address,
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
    match paired.first {
        First::Up => {}
        First::NoLinkDaemon => {
            eprintln!(
                "The daemon of your account does not run on the server, so nothing works yet."
            );
        }
        First::Version(mismatch) => eprintln!("{}", mismatch.message(&paired.server)),
        First::NotKnown => eprintln!("The server has removed this machine again."),
        First::Failed(error) => {
            eprintln!(
                "The first connection after the pairing failed: {}",
                shown(&error)
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use vmlab_link::accounts::{ClientNumber, LastConnection};

    use super::*;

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
