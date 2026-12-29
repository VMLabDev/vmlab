//! `vmlab server`: server mode (PRD §23.6). Unfinished, and in no release.

use std::path::Path;

use anyhow::Result;
use clap::Subcommand;
use vmlab_link::accounts::{Caller, FOLDER};

use super::lab::rt;
use super::text;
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
}

pub fn cmd_server(cmd: ServerCmd) -> Result<()> {
    eprintln!("Server mode is unfinished and not in any release.");
    match cmd {
        ServerCmd::Allow { user } => rt()?.block_on(allow(&user)),
    }
}

async fn allow(user: &str) -> Result<()> {
    let service = Caller::connect(Path::new(FOLDER), BUILD).await?;
    let (account, uid) = service.allow(user).await?;
    println!(
        "The account {} (uid {uid}) may use server mode.",
        text::data(&account, std::io::stdout())
    );
    Ok(())
}
